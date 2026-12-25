// Writes the RPC contract as one JSON document. usage: node export.mjs <contracts dir> <out>
import fs from "node:fs";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";

const [root, out] = process.argv.slice(2);
const load = (path) => import(pathToFileURL(path).href);
const { resolve } = createRequire(`${root}/package.json`);
const [Schema, AST, Getter, Effect, Option, { identity }] = await Promise.all(["Schema", "SchemaAST", "SchemaGetter", "Effect", "Option", "Function"].map((name) => load(resolve(`effect/${name}`))));

// JSON Schema shows an optional field's `undefined` as null, like a real null. Clearing a field and
// leaving it alone must stay apart in requests, so `undefined` is exported as this word instead.
const ABSENT = "(undefined)";
const undefinedType = Object.getPrototypeOf(Schema.Undefined.ast);
const encodeUndefined = undefinedType.toCodecJson;
undefinedType.toCodecJson = function () {
  const encoded = encodeUndefined.call(this);
  const link = encoded.encoding[0];
  encoded.encoding[0] = new link.constructor(Schema.Literal(ABSENT).ast, link.transformation);
  return encoded;
};

/** Takes the word out of a field's own type; says whether it was there. */
function withoutAbsent(schema) {
  if (schema.enum?.includes(ABSENT)) {
    const rest = schema.enum.filter((value) => value !== ABSENT);
    return [rest.length ? { ...schema, enum: rest } : undefined, true];
  }
  if (!schema.anyOf) return [schema, false];
  const members = schema.anyOf.map(withoutAbsent);
  return [{ ...schema, anyOf: members.map(([rest]) => rest).filter(Boolean) }, members.some(([, absent]) => absent)];
}

function resolveAbsent(value) {
  if (Array.isArray(value)) return value.map(resolveAbsent);
  if (!value || typeof value !== "object") return value;
  const [rest, absent] = withoutAbsent(value);
  // Outside an object there is no leaving out, so null stands for it.
  if (absent) return resolveAbsent({ anyOf: [rest, { type: "null" }].filter(Boolean) });
  if (Array.isArray(value.allOf)) {
    const note = value.allOf.find((part) => part[DECODING]);
    if (note) return { ...resolveAbsent({ ...value, allOf: value.allOf.filter((part) => part !== note) }), ...note };
    if (value.allOf.length === 0) return resolveAbsent(Object.fromEntries(Object.entries(value).filter(([key]) => key !== "allOf")));
  }
  if (!value.properties) return Object.fromEntries(Object.entries(value).map(([key, child]) => [key, resolveAbsent(child)]));
  const optional = new Set();
  const properties = Object.entries(value.properties).map(([name, field]) => {
    const [type, canBeAbsent] = withoutAbsent(field);
    if (canBeAbsent) optional.add(name);
    return [name, resolveAbsent(type ?? { type: "null" })];
  });
  return { ...value, properties: Object.fromEntries(properties), required: value.required?.filter((name) => !optional.has(name)) };
}

// ---- what decoding adds: values for missing fields, and values that stand for unreadable ones.
// JSON Schema describes only what is sent, so a field carries them in a note.

const DECODING = "decoding";
const garbage = { "(garbage)": true };
// A type that reads all of these as one value puts its own in place of what it cannot read.
const GARBAGE = [[[garbage]], "(garbage)", -0.5];
const isAnything = (ast) => ["Unknown", "Any"].includes(ast._tag) || (AST.isDeclaration(ast) && ast.annotations?.identifier === "Json");
const bare = (ast) => (ast._tag === "Union" && ast.types.some(AST.isUndefined) && ast.types.length === 2 ? ast.types.find((type) => !AST.isUndefined(type)) : ast);
/** The value a step of the decoder makes, or undefined for none. */
const convert = (link, input) => Option.getOrUndefined(Option.flatten(Effect.runSync(Effect.option(Getter.run(link.transformation.decode, input, {})))));

const withoutLastLink = (ast) => AST.replaceEncoding(ast, ast.encoding.length > 1 ? ast.encoding.slice(0, -1) : undefined);

/** A step that only acts on what is sent hides the decoding steps behind it. */
function ofDecoder(ast) {
  const last = ast.encoding?.at(-1).transformation;
  return last?._tag === "Middleware" && last.decode === identity ? ofDecoder(withoutLastLink(ast)) : ast;
}

/** The type behind the steps that only fill in a default or drop what they cannot read. */
function typed(ast) {
  for (;;) {
    ast = ofDecoder(ast);
    const link = ast.encoding?.at(-1);
    if (!link || link.transformation._tag !== "Transformation") return ast;
    const rest = withoutLastLink(ast);
    const from = bare(link.to), to = bare(AST.getLastEncoding(rest));
    const fills = AST.isOptional(link.to) && convert(link, Option.none()) !== undefined && convert(link, Option.some(garbage)) === garbage;
    if (fills || (isAnything(from) && !isAnything(to))) ast = AST.isOptional(link.to) ? AST.optionalKey(rest) : rest;
    else if (from._tag === "Arrays" && from.rest.some(isAnything) && to._tag === "Arrays" && to.rest[0]?._tag === "String") {
      // `[element, anything]` stands for a list without its unreadable elements. Lists of objects
      // that the decoder checks later, such as composer context, stay as sent.
      const list = Schema.Array(Schema.Union([Schema.make(to.rest[0]), Schema.Unknown])).ast;
      ast = AST.isOptional(link.to) ? AST.optionalKey(list) : list;
    } else return ast;
  }
}

/** What the contract's decoder makes of a field's value, in the form it would be sent. */
function decoded(ast, input) {
  const field = Schema.Struct({ value: Schema.make(ast) });
  const result = Schema.decodeUnknownOption(Schema.toCodecJson(field))(input);
  if (Option.isNone(result)) return;
  const { value } = result.value;
  if (value === undefined) return { absent: true };
  const encode = (type) => Schema.encodeUnknownSync(Schema.toCodecJson(type))(result.value).value;
  return { value: encode(field) ?? encode(Schema.toType(field)) };
}

/** Model options were once an object, which the decoder turns into the list they are now. */
function withOptionList(ast) {
  if (ast._tag !== "Union") return ast;
  const [list, legacy] = ast.types;
  const isLegacy = ast.types.length === 2 && list._tag === "Arrays" && legacy._tag === "Arrays" && AST.isObjects(AST.getLastEncoding(legacy));
  const types = isLegacy ? [list] : ast.types.map(withOptionList);
  if (types.every((type, i) => type === ast.types[i]) && !isLegacy) return ast;
  const union = new AST.Union(types, ast.options);
  return AST.isOptional(ast) ? AST.optionalKey(union) : union;
}

const annotated = new Map();
const annotate = (ast) => {
  if (!annotated.has(ast)) annotated.set(ast, AST.applyToSelfOrLastLinkEncodingIdempotent(annotateBody)(ofDecoder(ast)));
  return annotated.get(ast);
};
function annotateBody(ast) {
  if (!["Arrays", "Objects", "Union", "Suspend"].includes(ast._tag)) return ast;
  if (ast._tag !== "Objects") return ast.recur(annotate);
  const properties = ast.propertySignatures.map(({ name, type }) => {
    const note = {};
    const missing = AST.isOptional(AST.getLastEncoding(type)) && decoded(type, {});
    if (missing && !missing.absent) note.missing = missing.value;
    const answers = GARBAGE.map((value) => decoded(type, { value }));
    if (answers.every((answer) => answer && JSON.stringify(answer) === JSON.stringify(answers[0]))) note.unreadable = answers[0];
    const listed = type.encoding ? type : withOptionList(type);
    if (listed !== type) note.options = true;
    const own = annotate(typed(listed));
    return new AST.PropertySignature(name, Object.keys(note).length === 0 ? own : withNote(own, note));
  });
  const indexes = ast.indexSignatures.map(({ parameter, type }) => new AST.IndexSignature(parameter, annotate(type)));
  return new AST.Objects(properties, indexes, ast.annotations, ast.checks, ast.encoding, ast.context);
}
function withNote(ast, note) {
  if (ast.encoding) return AST.replaceEncoding(ast, [...ast.encoding.slice(0, -1), AST.mapLink(ast.encoding.at(-1), (to) => withNote(to, note))]);
  return AST.annotateKey(ast, { [DECODING]: note });
}

const contracts = await load(`${root}/src/index.ts`);
const { THREAD_SHELL_WIRE_POLICY, PROJECT_SHELL_WIRE_POLICY } = await load(`${root}/src/orchestrationV2ShellWire.ts`);

// Plain HTTP bodies a client needs besides the RPCs.
const HTTP_TYPES = [
  "ExecutionEnvironmentDescriptor",
  "AuthSessionState",
  "AuthBrowserSessionResult",
  "AuthAccessTokenResult",
  "AuthWebSocketTicketResult",
  "OrchestrationV2ShellHttpSnapshot",
  "OrchestrationV2ShellResumable",
  "OrchestrationV2ThreadDetailSnapshot",
  "OrchestrationV2ThreadBoundedSnapshot",
  "OrchestrationV2ThreadHistoryPage",
];

const definitions = {};
const sources = {};
const refOf = (name) => `#/$defs/${name.replace(/~/g, "~0").replace(/\//g, "~1")}`;

/** Two different schemas can carry one identifier; the later one gets a number. */
function register(doc) {
  const renamed = new Map();
  for (const [name, schema] of Object.entries(doc.definitions ?? {})) {
    const text = JSON.stringify(schema);
    let own = name;
    for (let n = 2; sources[own] !== undefined && sources[own] !== text; n++) own = `${name}${n}`;
    sources[own] = text;
    if (own !== name) renamed.set(refOf(name), refOf(own));
  }
  const fix = (value) =>
    Array.isArray(value)
      ? value.map(fix)
      : value && typeof value === "object"
        ? Object.fromEntries(Object.entries(value).map(([k, v]) => [k, k === "$ref" ? (renamed.get(v) ?? v) : fix(v)]))
        : value;
  for (const [name, schema] of Object.entries(doc.definitions ?? {})) {
    const own = renamed.get(refOf(name))?.slice(8) ?? name;
    definitions[own] ??= fix(schema);
  }
  return fix(doc.schema);
}

const isEmpty = (schema) => Object.keys(schema).length === 0;

/** Codecs that take any JSON export as `{}`; their target schema says what comes out. */
function toJson(schema) {
  const document = (from) => Schema.toJsonSchemaDocument(Schema.make(annotate(from.ast)), { includeAnnotationKey: (key) => key === DECODING });
  let doc = document(schema);
  if (isEmpty(doc.schema) && schema.to) doc = document(schema.to);
  doc = resolveAbsent(doc);
  let compact = false;
  // Wire markers: the server sets them to ask for a compact form, and decoding consumes them.
  for (const part of [doc.schema, ...(doc.schema.anyOf ?? [])]) {
    for (const marker of ["idTable", "compactShell"]) {
      if (part.properties?.[marker]?.enum?.[0] !== true) continue;
      delete part.properties[marker];
      compact = true;
    }
  }
  return { schema: register(doc), compact };
}

const pascal = (tag) => tag.replace(/(^|[^a-zA-Z0-9]+)([a-zA-Z0-9])/g, (_, _sep, letter) => letter.toUpperCase());
const roots = {};
const methods = [];
for (const [tag, rpc] of contracts.WsRpcGroup.requests) {
  const name = pascal(tag);
  const stream = Boolean(rpc.successSchema?.success && rpc.successSchema?.error);
  const output = toJson(stream ? rpc.successSchema.success : rpc.successSchema);
  const failures = [stream ? rpc.successSchema.error : rpc.errorSchema, ...[...rpc.middlewares].map((m) => m.error)]
    .filter(Boolean)
    .map((schema) => toJson(schema).schema)
    .filter((schema) => !schema.not);
  roots[`${name}Input`] = toJson(rpc.payloadSchema).schema;
  roots[`${name}Output`] = output.schema;
  roots[`${name}Error`] = { anyOf: failures };
  methods.push({ tag, name, stream, compact: output.compact });
}

const http = HTTP_TYPES.map((name) => {
  const { schema, compact } = toJson(contracts[name]);
  roots[name] = schema;
  return { name, compact };
});

// The contract's own names, so the Rust types can carry them.
const named = {};
for (const [name, value] of Object.entries(contracts)) {
  if (!Schema.isSchema(value)) continue;
  try {
    named[name] = toJson(value).schema;
  } catch {
    // Schemas without a JSON form never reach the wire.
  }
}

const policy = (fields) => Object.entries(fields).filter(([, rule]) => rule !== "keep" && rule !== "derived");
const shellDefaults = { thread: policy(THREAD_SHELL_WIRE_POLICY), project: policy(PROJECT_SHELL_WIRE_POLICY) };
fs.writeFileSync(out, JSON.stringify({ methods, http, roots, named, definitions, shellDefaults }));
console.log(`${methods.length} methods, ${Object.keys(named).length} named schemas`);
