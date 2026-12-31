import type { ManagedPolicyDocument } from "@rs3/contracts";
import {
  WINDOWS_POLICY_KEY,
  WINDOWS_POLICY_GROUPS,
  WINDOWS_POLICY_LISTS,
  WINDOWS_POLICY_VALUES,
} from "@rs3/shared/managedPolicyFile";

import { knownDriverLabels } from "./managedProviders.ts";

type ValueName = keyof typeof WINDOWS_POLICY_VALUES;
type ListKey = keyof typeof WINDOWS_POLICY_LISTS;

type Element =
  | {
      readonly kind: "text";
      readonly name: ValueName;
      readonly label: string;
      readonly json?: true;
    }
  | {
      readonly kind: "enum";
      readonly name: ValueName;
      readonly label: string;
      readonly items: ReadonlyArray<{ readonly value: string; readonly label: string }>;
      readonly defaultItem: number;
    }
  | {
      readonly kind: "checkbox";
      readonly list?: ListKey;
      readonly name: string;
      readonly label: string;
      readonly defaultChecked: boolean;
    };

interface Policy {
  readonly id: string;
  readonly title: string;
  readonly help: string;
  /** A policy whose Enabled and Disabled states are themselves the value. */
  readonly toggle?: ValueName;
  readonly elements?: ReadonlyArray<Element>;
}

const RUNTIME_MODES = [
  { value: "approval-required", label: "Supervised" },
  { value: "auto-accept-edits", label: "Auto-accept edits" },
  { value: "auto", label: "Auto" },
  { value: "full-access", label: "Full access" },
];

const policies = (): ReadonlyArray<Policy> => [
  {
    id: "Organization",
    title: "Organization",
    help: 'Required whenever any other rs3 policy is set: rs3 will not start with policies that do not name an organization.\n\nUsers see the name as "Managed by <organization>" beside every control the policy locks. The support URL is optional.',
    elements: [
      { kind: "text", name: "Organization", label: "Organization name" },
      { kind: "text", name: "SupportUrl", label: "Support URL (optional)" },
    ],
  },
  {
    id: "MaxRuntimeMode",
    title: "Broadest permission mode",
    help: "The broadest permission mode any thread may use, including threads agents and scheduled tasks start.\n\nA thread already above it cannot run another turn until someone lowers its mode. Under this limit, each provider's launch settings (binary path, launch arguments, environment variables) come only from the policy.\n\nDisabled or Not Configured: no restriction.",
    elements: [
      {
        kind: "enum",
        name: "MaxRuntimeMode",
        label: "Broadest permission mode",
        items: RUNTIME_MODES,
        defaultItem: 1,
      },
    ],
  },
  {
    id: "Clients",
    title: "Allowed clients",
    help: "What may connect to rs3 on this machine.\n\nWithout Remote, rs3 only listens on this machine, does not create pairing links, signs out devices that paired earlier. Check at least one client.\n\nDisabled or Not Configured: no restriction.",
    elements: [
      {
        kind: "checkbox",
        list: "Clients",
        name: "desktop",
        label: "Desktop app on this machine",
        defaultChecked: true,
      },
      {
        kind: "checkbox",
        list: "Clients",
        name: "local-browser",
        label: "A browser on this machine",
        defaultChecked: true,
      },
      {
        kind: "checkbox",
        list: "Clients",
        name: "remote",
        label: "Remote: other computers",
        defaultChecked: false,
      },
    ],
  },
  {
    id: "WebhookTasks",
    title: "Allow webhook tasks",
    help: "Disabled stops scheduled tasks from using webhook triggers. Existing webhook tasks are kept but do not run.",
    toggle: "WebhookTasks",
  },
  {
    id: "PreviewTunnel",
    title: "Allow the preview tunnel",
    help: "Disabled stops other devices from opening this machine's local servers through rs3: no port forwarding.",
    toggle: "PreviewTunnel",
  },
  {
    id: "LinkedEnvironments",
    title: "Allow node groups",
    help: "Disabled stops rs3 on this machine from working with other machines in a node group. A machine already in one stops answering the others, and its user can still leave the group.",
    toggle: "LinkedEnvironments",
  },
  {
    id: "WorktreeLayoutCommands",
    title: "Allow project worktree layout commands",
    help: "Disabled stops rs3 from running the worktreeLayout commands a project's rs3.json declares, whether or not a user approved them. Such a project gets no new worktree threads; existing thread folders are restored and removed without the project's commands.",
    toggle: "WorktreeLayoutCommands",
  },
  {
    id: "AllowedDrivers",
    title: "Allowed providers",
    help: "Only the checked providers may run. Threads on other providers stay, marked unavailable.\n\nDisabled or Not Configured: no restriction.",
    elements: knownDriverLabels().map(({ driver, label }) => ({
      kind: "checkbox" as const,
      list: "AllowedDrivers" as const,
      name: driver,
      label,
      defaultChecked: driver === "opencode",
    })),
  },
  {
    id: "Settings",
    title: "Managed settings (JSON)",
    help: 'Defaults and locks for server settings, as the "settings" object of a rs3 policy. Each key is a setting path; each value is {"value": ..., "locked": true|false}.\n\nExample: {"defaultAutoPull": {"value": false, "locked": true}}\n\nRun "rs3 policy check" on a policy file with the same object to validate it first.',
    elements: [{ kind: "text", name: "Settings", label: "Settings JSON", json: true }],
  },
  {
    id: "ProviderInstances",
    title: "Provider settings (JSON)",
    help: 'Fields set on every instance of a provider, as the "limits.providers.instances" object of a rs3 policy: environment variables and binaryPath.\n\nExample: {"opencode": {"locked": true, "binaryPath": "opencode"}}\n\nEvery user on the machine can read this value, so do not put credentials in it.',
    elements: [
      { kind: "text", name: "ProviderInstances", label: "Provider settings JSON", json: true },
    ],
  },
];

const escapeXml = (text: string) =>
  text
    .replaceAll("&", "&amp;")
    .replaceAll("<", "&lt;")
    .replaceAll(">", "&gt;")
    .replaceAll('"', "&quot;")
    // XML parsers can normalize literal carriage returns before decoding text.
    .replaceAll("\r", "&#13;");

// ADMX keys are relative to the hive the policy class picks.
const ADMX_KEY = WINDOWS_POLICY_KEY.replace(/^HKLM\\/, "");
const elementId = (element: Element) =>
  element.kind === "checkbox" && element.list !== undefined
    ? `${element.list}_${element.name}`
    : element.name;

const admxElement = (element: Element) => {
  const id = elementId(element);
  switch (element.kind) {
    case "text":
      return `<text id="${id}" valueName="${element.name}"${
        element.name === "Organization" ? ' required="true"' : ""
      }${element.json ? ' maxLength="32767"' : ""} />`;
    case "enum":
      return [
        `<enum id="${id}" valueName="${element.name}" required="true">`,
        ...element.items.map(
          (item) =>
            `  <item displayName="$(string.${id}_${item.value})"><value><string>${item.value}</string></value></item>`,
        ),
        "</enum>",
      ].join("\n          ");
    case "checkbox":
      return `<boolean id="${id}"${
        element.list === undefined ? "" : ` key="${ADMX_KEY}\\${element.list}"`
      } valueName="${escapeXml(element.name)}"><trueValue><decimal value="1" /></trueValue><falseValue><decimal value="0" /></falseValue></boolean>`;
  }
};

/** The language-neutral Group Policy template. */
export function windowsAdmx(): string {
  const body = policies().map((policy) => {
    const head = `<policy name="${policy.id}" class="Machine" displayName="$(string.${policy.id})" explainText="$(string.${policy.id}_Help)" key="${ADMX_KEY}"`;
    const common = `<parentCategory ref="rs3" />\n      <supportedOn ref="SUPPORTED_Rs3" />`;
    if (policy.toggle !== undefined) {
      return `    ${head} valueName="${policy.toggle}">
      ${common}
      <enabledValue><decimal value="1" /></enabledValue>
      <disabledValue><decimal value="0" /></disabledValue>
    </policy>`;
    }
    const grouped = Object.hasOwn(WINDOWS_POLICY_GROUPS, policy.id);
    return `    ${head}${grouped ? ` valueName="${policy.id}"` : ""} presentation="$(presentation.${policy.id})">
      ${common}${grouped ? '\n      <enabledValue><decimal value="1" /></enabledValue>\n      <disabledValue><decimal value="0" /></disabledValue>' : ""}
      <elements>
        ${(policy.elements ?? []).map(admxElement).join("\n        ")}
      </elements>
    </policy>`;
  });
  return `<?xml version="1.0" encoding="utf-8"?>
<policyDefinitions xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" revision="1.0" schemaVersion="1.0" xmlns="http://schemas.microsoft.com/GroupPolicy/2006/07/PolicyDefinitions">
  <policyNamespaces>
    <target prefix="rs3" namespace="Rs3Tools.Policies.rs3" />
  </policyNamespaces>
  <resources minRequiredRevision="1.0" />
  <supportedOn>
    <definitions>
      <definition name="SUPPORTED_Rs3" displayName="$(string.SUPPORTED_Rs3)" />
    </definitions>
  </supportedOn>
  <categories>
    <category name="rs3" displayName="$(string.rs3)" />
  </categories>
  <policies>
${body.join("\n")}
  </policies>
</policyDefinitions>
`;
}

const presentationElement = (element: Element) => {
  const id = elementId(element);
  switch (element.kind) {
    case "text":
      return `<textBox refId="${id}"><label>${escapeXml(element.label)}</label></textBox>`;
    case "enum":
      return `<dropdownList refId="${id}" noSort="true" defaultItem="${element.defaultItem}">${escapeXml(element.label)}</dropdownList>`;
    case "checkbox":
      return `<checkBox refId="${id}" defaultChecked="${element.defaultChecked}">${escapeXml(element.label)}</checkBox>`;
  }
};

/** The en-US strings and dialog layouts for `windowsAdmx`. */
export function windowsAdml(): string {
  const strings: Array<readonly [string, string]> = [
    ["rs3", "rs3"],
    ["SUPPORTED_Rs3", "rs3 with managed policy support"],
  ];
  const presentations: Array<string> = [];
  for (const policy of policies()) {
    strings.push([policy.id, policy.title], [`${policy.id}_Help`, policy.help]);
    for (const element of policy.elements ?? []) {
      if (element.kind === "enum") {
        for (const item of element.items) {
          strings.push([`${elementId(element)}_${item.value}`, item.label]);
        }
      }
    }
    if (policy.elements !== undefined) {
      presentations.push(
        `      <presentation id="${policy.id}">\n        ${policy.elements.map(presentationElement).join("\n        ")}\n      </presentation>`,
      );
    }
  }
  return `<?xml version="1.0" encoding="utf-8"?>
<policyDefinitionResources xmlns:xsd="http://www.w3.org/2001/XMLSchema" xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" revision="1.0" schemaVersion="1.0" xmlns="http://schemas.microsoft.com/GroupPolicy/2006/07/PolicyDefinitions">
  <displayName>rs3</displayName>
  <description>Policies for rs3</description>
  <resources>
    <stringTable>
${strings.map(([id, text]) => `      <string id="${id}">${escapeXml(text)}</string>`).join("\n")}
    </stringTable>
    <presentationTable>
${presentations.join("\n")}
    </presentationTable>
  </resources>
</policyDefinitionResources>
`;
}

const plistValue = (value: unknown, indent: string): string => {
  const inner = `${indent}  `;
  if (typeof value === "string") return `${indent}<string>${escapeXml(value)}</string>`;
  if (typeof value === "boolean") return `${indent}<${value} />`;
  if (typeof value === "number") {
    return Number.isInteger(value)
      ? `${indent}<integer>${value}</integer>`
      : `${indent}<real>${value}</real>`;
  }
  if (Array.isArray(value)) {
    return `${indent}<array>\n${value.map((item) => plistValue(item, inner)).join("\n")}\n${indent}</array>`;
  }
  const entries = Object.entries(value as Record<string, unknown>);
  return `${indent}<dict>\n${entries
    .map(([key, item]) => `${inner}<key>${escapeXml(key)}</key>\n${plistValue(item, inner)}`)
    .join("\n")}\n${indent}</dict>`;
};

/** Where `value` holds a `null`, as path segments, or undefined when it holds none. */
const nullPath = (
  value: unknown,
  path: ReadonlyArray<string>,
): ReadonlyArray<string> | undefined => {
  if (value === null) return path;
  if (typeof value !== "object") return undefined;
  for (const [key, item] of Object.entries(value)) {
    const found = nullPath(item, [...path, key]);
    if (found !== undefined) return found;
  }
  return undefined;
};

/** A device configuration profile that installs `document` for `local.rs3.desktop`. */
export function macosProfile(
  document: ManagedPolicyDocument,
  uuids: { readonly profile: string; readonly payload: string },
):
  | { readonly _tag: "Valid"; readonly profile: string }
  | { readonly _tag: "Invalid"; readonly reason: string } {
  // A plist has no null, and a setting may be locked empty.
  const empty = nullPath(document, []);
  if (empty !== undefined) {
    const setting =
      empty[0] === "settings" && empty.at(-1) === "value" ? empty.slice(0, -1) : empty;
    return {
      _tag: "Invalid",
      reason: `${setting.join(".")} is null, which a configuration profile cannot hold; deploy this policy as a file.`,
    };
  }
  const profile = {
    PayloadContent: [
      {
        PayloadDisplayName: "rs3 policy",
        PayloadIdentifier: `local.rs3.desktop.policy.${uuids.payload}`,
        PayloadType: "local.rs3.desktop",
        PayloadUUID: uuids.payload,
        PayloadVersion: 1,
        ...document,
      },
    ],
    PayloadDescription: "Configures rs3 for every user on this Mac.",
    PayloadDisplayName: `rs3 policy for ${document.organization}`,
    PayloadIdentifier: `local.rs3.desktop.policy`,
    PayloadOrganization: document.organization,
    PayloadScope: "System",
    PayloadType: "Configuration",
    PayloadUUID: uuids.profile,
    PayloadVersion: 1,
  };
  return {
    _tag: "Valid",
    profile: `<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
${plistValue(profile, "")}
</plist>
`,
  };
}
