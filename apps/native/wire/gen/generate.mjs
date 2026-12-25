// Turns the exported contract into Rust. usage: node generate.mjs <schema.json> <generated.rs> <roundtrip_methods.rs>
// Structurally identical shapes share one type. Rust names come from the contract where it has one.
import fs from "node:fs";

const { methods, http, roots, named, definitions, shellDefaults } = JSON.parse(fs.readFileSync(process.argv[2]));

// ---- names

const pascal = (text) => {
  const name = text
    .split(/[^a-zA-Z0-9]+/)
    .filter(Boolean)
    .map((word) => word[0].toUpperCase() + word.slice(1))
    .join("");
  if (name === "") return "Blank";
  return /^\d/.test(name) ? `N${name}` : name === "Self" ? "SelfValue" : name;
};
const KEYWORDS = new Set(
  "as async await break const continue crate dyn else enum extern false fn for if impl in let loop match mod move mut pub ref return self static struct super trait true type unsafe use where while abstract become box do final gen macro override priv try typeof unsized virtual yield".split(" "),
);
const snake = (text) => {
  const name = text
    .replace(/^_+/, "")
    .replace(/([a-z0-9])([A-Z])/g, "$1_$2")
    .replace(/([A-Z]+)([A-Z][a-z])/g, "$1_$2")
    .replace(/[^a-zA-Z0-9]+/g, "_")
    .toLowerCase();
  return KEYWORDS.has(name) ? `${name}_` : /^\d/.test(name) ? `n${name}` : name;
};
const singular = (name) => name.replace(/ies$/, "y").replace(/([^s])s$/, "$1");
const distinct = (names) => {
  const seen = new Set();
  return names.map((name) => {
    let own = name;
    for (let n = 2; seen.has(own); n++) own = name + n;
    seen.add(own);
    return own;
  });
};

// ---- JSON Schema -> shapes, dropping validation rules

const refName = (ref) => ref.split("/").pop().replace(/~1/g, "/").replace(/~0/g, "~");
const text = JSON.stringify;
const isAnything = (schema) => Object.keys(schema).length === 0;
const NON_FINITE = text(["-Infinity", "Infinity", "NaN"]);

const refsIn = (value, found = new Set()) => {
  if (value && typeof value === "object") {
    if (typeof value.$ref === "string") found.add(refName(value.$ref));
    for (const child of Object.values(value)) refsIn(child, found);
  }
  return found;
};
const recursive = new Set(
  Object.keys(definitions).filter((start) => {
    const seen = new Set();
    const queue = [...refsIn(definitions[start])];
    for (const name of queue) {
      if (seen.has(name)) continue;
      seen.add(name);
      queue.push(...refsIn(definitions[name]));
    }
    return seen.has(start);
  }),
);
const resolved = new Map();
const resolve = (name) => {
  if (!resolved.has(name)) resolved.set(name, shape(definitions[name]));
  return resolved.get(name);
};

const literalOf = (type) => (type.k === "enum" && type.v.length === 1 ? type.v[0] : undefined);

/** The contract adds a loose `{ tag: string }` member to skip unknown variants; ours keep them already. */
function isFallbackFor(loose, exact) {
  if (loose.k === "opt") loose = loose.t;
  if (loose.k === "str" || loose.k === "any") {
    return exact.k === "enum" || loose.k !== "str";
  }
  if (exact.k === "union") return exact.v.some((member) => isFallbackFor(loose, member));
  if (loose.k !== "struct" || exact.k !== "struct") return false;
  return loose.f.every(([name, type]) => {
    const twin = exact.f.find((field) => field[0] === name);
    return twin && (text(twin[1]) === text(type) || isFallbackFor(type, twin[1]));
  });
}

/** A variant that is also sent without some of its fields: `short` has the same tag and only part of them. */
function allowShorter(exact, short) {
  if (exact === short || exact.k !== "struct" || short.k !== "struct" || !short.f.some(([, type]) => literalOf(type) !== undefined)) return exact;
  const has = (name, type) => short.f.some((field) => field[0] === name && text(field[1]) === text(type));
  if (short.f.filter(([name, type]) => exact.f.some((field) => field[0] === name && text(field[1]) === text(type))).length < short.f.length) return exact;
  return { ...exact, f: exact.f.map(([name, type, required, ...rest]) => [name, type, required && has(name, type), ...rest]) };
}

function unionShape(schemas) {
  let optional = false;
  let members = [];
  const add = (type) => {
    if (type.k === "null") optional = true;
    else if (type.k === "opt") {
      optional = true;
      add(type.t);
    } else if (type.k === "union") type.v.forEach(add);
    else if (!members.some((member) => text(member) === text(type))) members.push(type);
  };
  schemas.map(shape).forEach(add);
  members = members.map((exact) => members.reduce(allowShorter, exact));
  members = members.filter((loose) => !members.some((exact) => exact !== loose && loose.k === "struct" && isFallbackFor(loose, exact)));
  if (members.some((member) => member.k === "any")) return { k: "any" };
  if (members.some((m) => m.k === "num")) members = members.filter((m) => m.k !== "enum" || text(m.v) !== NON_FINITE);
  if (members.some((m) => m.k === "str")) members = members.filter((m) => m.k !== "enum");
  const enums = members.filter((m) => m.k === "enum");
  if (enums.length > 1) {
    members = [{ k: "enum", v: [...new Set(enums.flatMap((m) => m.v))].sort() }, ...members.filter((m) => m.k !== "enum")];
  }
  if (members.length === 0) return { k: "null" };
  const type = members.length === 1 ? members[0] : { k: "union", v: members };
  return optional ? { k: "opt", t: type } : type;
}

function shape(schema) {
  if (schema.$ref) {
    const name = refName(schema.$ref);
    return recursive.has(name) ? { k: "ref", n: name } : resolve(name);
  }
  if (schema.enum) {
    if (schema.enum.every((v) => typeof v === "string")) return { k: "enum", v: [...schema.enum].sort() };
    if (schema.enum.every((v) => typeof v === "boolean")) return { k: "bool" };
    return { k: schema.enum.every(Number.isInteger) ? "int" : "any" };
  }
  if (schema.anyOf) return unionShape(schema.anyOf);
  switch (schema.type) {
    case "null": return { k: "null" };
    case "string": return { k: "str" };
    case "boolean": return { k: "bool" };
    case "integer": return { k: "int" };
    case "number": return { k: "num" };
    case "array": {
      const items = schema.items ?? {};
      if (schema.prefixItems?.some((item) => text(item) !== text(items))) return { k: "arr", t: { k: "any" } };
      // `[element, anything]` means: skip the elements this build cannot read.
      const known = items.anyOf?.filter((member) => !isAnything(member));
      if (known?.length && known.length < items.anyOf.length) return { k: "arr", t: unionShape(known), skip: true };
      return { k: "arr", t: shape(items) };
    }
    case "object": {
      const fields = Object.entries(schema.properties ?? {});
      if (fields.length === 0) {
        const values = schema.additionalProperties;
        return values && typeof values === "object" ? { k: "map", t: shape(values) } : { k: "any" };
      }
      const required = new Set(schema.required);
      return { k: "struct", f: fields.map(([name, s]) => [name, shape(s), required.has(name), ...(s.decoding ? [s.decoding] : [])]).sort((a, b) => (a[0] < b[0] ? -1 : 1)) };
    }
  }
  return { k: "any" };
}

// ---- one type for what is sent and received
// Only received values get defaults, so a request's shape takes them over from its received twin.

const mapShape = (type, map) => {
  if (type.t) return { ...type, t: map(type.t) };
  if (type.k === "union") return { ...type, v: type.v.map(map) };
  if (type.k === "struct") return { ...type, f: type.f.map(([name, t, ...rest]) => [name, map(t), ...rest]) };
  return type;
};
const withoutDecoding = (type) => {
  const plain = mapShape(type, withoutDecoding);
  return plain.k === "struct" ? { ...plain, f: plain.f.map((field) => field.slice(0, 3)) } : plain;
};
const received = new Map();
const isInput = (name) => name.endsWith("Input");
const noteReceived = (type) => {
  mapShape(type, (child) => (noteReceived(child), child));
  if (type.k !== "struct") return;
  const key = text(withoutDecoding(type));
  received.set(key, (received.get(key) ?? new Map()).set(text(type), type));
};
for (const [name, schema] of Object.entries(roots)) if (!isInput(name)) noteReceived(shape(schema));
const asReceived = (type) => {
  const twins = type.k === "struct" ? received.get(text(withoutDecoding(type))) : undefined;
  return twins?.size === 1 ? [...twins.values()][0] : mapShape(type, asReceived);
};
const shapeOf = (name, schema) => (isInput(name) ? asReceived(shape(schema)) : shape(schema));

// ---- shapes -> Rust

const TAGS = ["_tag", "type", "kind"];
const byTagPreference = (a, b) => (TAGS.indexOf(a) + 1 || 9) - (TAGS.indexOf(b) + 1 || 9);

/** The field that tells a union's members apart, and the members under each of its values. */
function discriminator(members) {
  if (!members.every((member) => member.k === "struct")) return;
  const candidates = [];
  for (const [name] of members[0].f) {
    const groups = new Map();
    const usable = members.every((member) => {
      const field = member.f.find((f) => f[0] === name);
      if (!field?.[2] || field[1].k !== "enum") return false;
      const key = text(field[1].v);
      groups.set(key, [...(groups.get(key) ?? []), member]);
      return true;
    });
    const values = [...groups.keys()].flatMap((key) => JSON.parse(key));
    if (usable && groups.size > 1 && new Set(values).size === values.length) candidates.push([name, groups]);
  }
  candidates.sort((a, b) => b[1].size - a[1].size || byTagPreference(a[0], b[0]));
  return candidates[0];
}

const reserved = "Blank Box Clone Copy Debug Default Deserialize Deserializer Empty Eq Expanded Hash Lenient Map None Num Ok Err Option PartialEq Result Self Serialize Serializer Some String Value Vec".split(" ");
const used = new Set(reserved);
const names = new Map();
const items = [];
const counts = { struct: 0, enum: 0, tagged: 0, untagged: 0 };

const preferred = new Map();
const prefer = (name, type) => {
  if (type.k === "opt" || type.k === "arr" || type.k === "map") return;
  if (!preferred.has(text(type))) preferred.set(text(type), pascal(name));
};
for (const [name, schema] of Object.entries(named).sort(([a], [b]) => a.length - b.length || (a < b ? -1 : 1))) prefer(name, asReceived(shape(schema)));
for (const name of Object.keys(definitions)) if (!/^_|^Union/.test(name)) prefer(name.replace(/Encoded$/, ""), resolve(name));

const claim = (key, hints) => {
  const wanted = [preferred.get(key), ...hints].filter(Boolean);
  let name = wanted.find((candidate) => !used.has(candidate));
  for (let n = 2; name === undefined; n++) if (!used.has(wanted.at(-1) + n)) name = wanted.at(-1) + n;
  used.add(name);
  names.set(key, name);
  return name;
};

/** Unions with older forms that decoding turns into the current ones. */
const SETTLED = { OrchestrationV2NotificationSource: "crate::legacy::notification_source" };

/** Short names clients use already, with the type each one came from. A new type must not take them. */
const OWNERS = { Field: "OrchestrationV2TurnItemSecretRequest" };

const literalName = (value) => {
  const key = `literal ${value}`;
  if (names.has(key)) return names.get(key);
  const name = claim(key, [`Literal${pascal(value)}`]);
  items.push(`literal!(${name}, ${text(value)});`);
  return name;
};

// Constructors are only worth their size on types that requests are built from.
const inRequests = new Set();
const markRequest = (type) => {
  if (type.k === "ref") {
    if (inRequests.has(type.n)) return;
    inRequests.add(type.n);
    return markRequest(resolve(type.n));
  }
  if (type.t) return markRequest(type.t);
  if (type.k === "union") type.v.forEach(markRequest);
  if (type.k === "struct") {
    inRequests.add(text(type));
    type.f.forEach((field) => markRequest(field[1]));
  }
};
for (const { name } of methods) markRequest(shapeOf(`${name}Input`, roots[`${name}Input`]));

function rust(type, hint, context = "") {
  switch (type.k) {
    case "str": return "String";
    case "bool": return "bool";
    case "int": return "i64";
    case "num": return "Num";
    case "any": return "Value";
    case "null": return "()";
    case "opt": return `Option<${rust(type.t, hint, context)}>`;
    case "arr": return `${type.skip ? "Lenient" : "Vec"}<${rust(type.t, singular(hint), context)}>`;
    case "map": return `Map<String, ${rust(type.t, `${hint}Value`, context)}>`;
    case "ref": return `Box<${rust(resolve(type.n), pascal(type.n.replace(/Encoded$/, "")))}>`;
  }
  const key = text(type);
  if (names.has(key)) return names.get(key);
  const name = claim(key, (OWNERS[hint] ?? context) === context ? [hint, context + hint] : [context + hint]);
  const slot = items.push("") - 1;
  if (type.k === "enum") items[slot] = enumItem(name, type);
  else if (type.k === "struct") items[slot] = structItem(name, type, inRequests.has(key));
  else items[slot] = unionItem(name, type);
  return name;
}

function enumItem(name, type) {
  counts.enum++;
  const members = distinct(["Other", ...type.v.map(pascal)]).slice(1);
  return `open_enum!(${name} {\n${type.v.map((value, i) => `    ${text(value)} => ${members[i]},`).join("\n")}\n});`;
}

const defaultFns = new Map();
/** The function that makes the value a missing field stands for. */
function missing(value, type) {
  if (type.k === "opt" && value === null) return "given";
  const isBlank = type.k === "arr" ? value.length === 0 : type.k === "map" ? Object.keys(value).length === 0 : { str: "", bool: false, int: 0, num: 0 }[type.k] === value;
  if (isBlank) return "given";
  const json = text(value);
  if (!defaultFns.has(json)) defaultFns.set(json, `default_${defaultFns.size + 1}`);
  return defaultFns.get(json);
}

/** The function that reads a field which decodes to a default when this build cannot read it. */
function unreadable({ absent, value }, type) {
  const inner = type.k === "opt" ? type.t : type;
  if (!absent && value !== null && value.length !== 0) throw new Error(`no fallback ${text(value)}`);
  const isOpen = inner.k === "enum" || (inner.k === "union" && discriminator(inner.v));
  return `${isOpen ? "known" : "readable"}${absent ? "" : "_or_default"}`;
}

function structItem(name, type, buildable) {
  counts.struct++;
  const literals = type.f.filter(([, t, required]) => required && literalOf(t) !== undefined).sort((a, b) => byTagPreference(a[0], b[0]));
  const tag = literals[0];
  const fields = type.f.filter((field) => field !== tag);
  const fieldNames = distinct(fields.map(([wire]) => snake(wire)));
  const lines = [];
  const required = [];
  const body = fields.map(([wire, t, isRequired, decoding = {}], i) => {
    const attributes = fieldNames[i] === wire ? [] : [`rename = ${text(wire)}`];
    const literal = isRequired ? literalOf(t) : undefined;
    let rustType = literal === undefined ? rust(t, pascal(wire), name) : literalName(literal);
    if (literal !== undefined) attributes.push("default");
    else if (isRequired) {
      required.push([fieldNames[i], rustType]);
      // JSON leaves out a value that is undefined.
      if (t.k === "any") attributes.push("default");
    }
    else {
      attributes.push(decoding.missing === undefined ? "default" : `default = "${missing(decoding.missing, t)}"`, 'skip_serializing_if = "Option::is_none"');
      if (decoding.options) attributes.push('deserialize_with = "model_options"');
      else if (decoding.unreadable) attributes.push(`deserialize_with = "${unreadable(decoding.unreadable, t)}"`);
      else if (t.k === "opt" || t.k === "any") attributes.push('deserialize_with = "present"');
      rustType = `Option<${rustType}>`;
    }
    return `${attributes.length ? `    #[serde(${attributes.join(", ")})]\n` : ""}    pub ${fieldNames[i]}: ${rustType},`;
  });
  lines.push(`#[derive(Clone, Debug, PartialEq, Serialize, Deserialize${required.length ? "" : ", Default"})]`);
  if (tag) lines.push(`#[serde(tag = ${text(tag[0])}, rename = ${text(literalOf(tag[1]))})]`);
  lines.push(`pub struct ${name} {`, ...body, "}");
  if (buildable && required.length && required.length < fields.length) {
    const takes = ([field, t]) => `${field}: ${t === "String" ? "impl Into<String>" : t}`;
    const gives = ([field, t]) => (t === "String" ? `${field}: ${field}.into()` : field);
    const set = new Set(required.map(([field]) => field));
    const rest = fieldNames.filter((field) => !set.has(field)).map((field) => `${field}: Default::default()`);
    const isSwappable = new Set(required.map(([, t]) => t)).size < required.length;
    const requiredName = `${name}Required`;
    lines.push(
      `impl ${name} {`,
      ...(isSwappable ? [`    #[deprecated(note = "arguments of one type are easy to swap: use ${requiredName}")]`] : []),
      `    pub fn new(${required.map(takes).join(", ")}) -> Self {`,
      `        Self { ${[...required.map(gives), ...rest].join(", ")} }`,
      "    }",
      "}",
    );
    if (isSwappable) {
      if (used.has(requiredName)) throw new Error(`${requiredName} is taken`);
      used.add(requiredName);
      lines.push(
        `/// The fields every \`${name}\` has. Turn it into one with \`into()\` and set the optional fields there.`,
        "#[derive(Clone, Debug, PartialEq)]",
        `pub struct ${requiredName} {`,
        ...required.map(([field, t]) => `    pub ${field}: ${t},`),
        "}",
        `impl From<${requiredName}> for ${name} {`,
        `    fn from(from: ${requiredName}) -> Self {`,
        `        Self { ${[...required.map(([field]) => `${field}: from.${field}`), ...rest].join(", ")} }`,
        "    }",
        "}",
      );
    }
  }
  return lines.join("\n");
}

const groupName = (values) => {
  const words = values.map((value) => value.split(/[^a-zA-Z0-9]+/));
  const shared = words[0].filter((word, i) => words.every((other) => other[i] === word));
  return shared.length ? `${pascal(shared.join(" "))}Changed` : values.map(pascal).join("Or");
};

function unionItem(name, type) {
  const found = discriminator(type.v);
  if (!found) return untaggedItem(name, type);
  counts.tagged++;
  const [tag, groups] = found;
  const keys = [...groups.keys()].map((key) => JSON.parse(key));
  const variants = distinct([
    "Unknown",
    ...keys.map((values) => (values.length === 1 ? pascal(values[0]) : groupName(values))),
  ]).slice(1);
  const arms = [...groups.values()].map((members, i) => {
    const member = members.length === 1 ? members[0] : { k: "union", v: members };
    return `    ${keys[i].map(text).join(" | ")} => ${variants[i]}(${rust(member, name + variants[i])}),`;
  });
  const settle = SETTLED[name] ? ` then ${SETTLED[name]}` : "";
  return `tagged!(${name}, ${text(tag)} {\n${arms.join("\n")}\n}${settle});`;
}

function untaggedItem(name, type) {
  counts.untagged++;
  // Serde takes the first member that fits, so the most demanding ones go first.
  const demand = (member) => (member.k === "struct" ? member.f.filter((field) => field[2]).length : member.k === "str" ? -1 : 0);
  const members = [...type.v].sort((a, b) => demand(b) - demand(a));
  const structs = members.filter((member) => member.k === "struct");
  const demands = (struct) => struct.f.filter(([, t, required]) => required && literalOf(t) === undefined).map(([wire]) => wire);
  structs.forEach((member, i) => {
    const greedy = demands(member).every((field) => structs.slice(i + 1).some((other) => demands(other).includes(field)));
    if (greedy && i + 1 < structs.length && !type.v.some((m) => inRequests.has(text(m)))) throw new Error(`${name}: nothing tells its members apart`);
  });
  const own = (struct) => demands(struct).find((field) => structs.every((other) => other === struct || !demands(other).includes(field)));
  const labels = members.map((member) => (member.k === "struct" ? (preferred.get(text(member)) ?? pascal(own(member) ?? member.f.map((field) => literalOf(field[1])).find(Boolean) ?? "object")) : { str: "Text", bool: "Flag", int: "Integer", num: "Number", arr: "List", enum: "Keyword" }[member.k] ?? pascal(member.k)));
  const variants = distinct(["Unknown", ...labels]).slice(1);
  const lines = members.map((member, i) => {
    const inner = rust(member, name + variants[i]);
    return `    ${variants[i]}(${member.k === "struct" ? `Box<${inner}>` : inner}),`;
  });
  return `#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]\n#[serde(untagged)]\npub enum ${name} {\n${lines.join("\n")}\n    Unknown(Value),\n}`;
}

// ---- output

const compactMethods = new Set(methods.filter((m) => m.compact).map((m) => `${m.name}Output`));
const rootTypes = new Map();
for (const [name, schema] of Object.entries(roots)) {
  const noPayload = name.endsWith("Input") && schema.not;
  rootTypes.set(name, noPayload ? "Empty" : rust(shapeOf(name, schema), pascal(name)));
}

// The other names the contract has for a type that was generated.
const generated = new Set(names.values());
const aliases = [];
const alias = (name, type) => {
  if (used.has(name) || !/^[\w<>, ]+$/.test(type)) return;
  used.add(name);
  aliases.push(`pub type ${name} = ${type};`);
};
for (const [name, type] of rootTypes) alias(pascal(name), type);
for (const [name, schema] of Object.entries(named)) {
  const type = names.get(text(asReceived(shape(schema))));
  if (type) alias(pascal(name), type);
}

const outputType = (name) => (compactMethods.has(name) ? `Expanded<${rootTypes.get(name)}>` : rootTypes.get(name));
const scoped = (type) => type.replace(/\w+/g, (word) => (generated.has(word) ? `super::${word}` : word));
const method = ({ tag, name, stream }) => `    #[doc = ${text(`\`${tag}\``)}]
    #[derive(Clone, Copy, Debug)]
    pub struct ${name};
    impl crate::Rpc for ${name} {
        const TAG: &'static str = ${text(tag)};
        const STREAM: bool = ${stream};
        type Input = ${scoped(rootTypes.get(`${name}Input`))};
        type Output = ${scoped(outputType(`${name}Output`))};
        type Error = ${scoped(rootTypes.get(`${name}Error`))};
    }`;

const defaultRule = (rule) =>
  rule === "null" ? "Null" : rule === "empty-array" ? "EmptyArray" : typeof rule.default === "string" ? `Text(${text(rule.default)})` : typeof rule.default === "boolean" ? `Bool(${rule.default})` : `Int(${rule.default})`;
const defaults = (name, fields) =>
  `pub(crate) const ${name}: &[(&str, ShellDefault)] = &[\n${fields.map(([field, rule]) => `    (${text(field)}, ShellDefault::${defaultRule(rule)}),`).join("\n")}\n];`;

const [out, table] = process.argv.slice(3);
const HEADER = "// @generated by gen/update.sh from the RPC contract. Do not edit.\n";
fs.writeFileSync(
  out,
  `${HEADER}use crate::support::*;

${items.join("\n\n")}

${aliases.join("\n")}

${defaults("THREAD_SHELL_DEFAULTS", shellDefaults.thread)}

${defaults("PROJECT_SHELL_DEFAULTS", shellDefaults.project)}

${[...defaultFns].map(([json, name]) => `fn ${name}<T: DeserializeOwned>() -> Option<T> {\n    from_default(${text(json)})\n}`).join("\n")}

/// One unit struct per server method.
pub mod methods {
    use crate::support::*;
${methods.map(method).join("\n")}
}
`,
);
fs.writeFileSync(
  table,
  `${HEADER}use rs3_wire::{Expanded, generated, methods::*};

pub fn run(tag: &str, part: &str, body: &str) -> super::Outcome {
    match tag {
${methods.map(({ tag, name }) => `        ${text(tag)} => super::run::<${name}>(part, body),`).join("\n")}
${http.map(({ name, compact }) => `        ${text(name)} => super::decode::<${compact ? `Expanded<generated::${name}>` : `generated::${name}`}>(body),`).join("\n")}
        _ => Err("no such method".into()),
    }
}
`,
);
console.log({ ...counts, aliases: aliases.length, recursive: [...recursive] });
