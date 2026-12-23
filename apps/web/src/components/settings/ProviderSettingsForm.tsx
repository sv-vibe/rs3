import { useState } from "react";
import * as Option from "effect/Option";
import * as Schema from "effect/Schema";
import {
  isSecretSetting,
  type EnvironmentId,
  type ProviderSettingsFormAnnotation,
  type ProviderSettingsFormControl,
  type ProviderSettingsFormOption,
  type ProviderSettingsFormSchemaAnnotation,
  type SecretReference,
} from "@t3tools/contracts";
import { mSource, msg, T, useGT, useMessages, type Msg } from "gt-react";
import { XIcon } from "lucide-react";

import type { MessageResolver } from "../../i18n/messages";
import { Button, InlineButton } from "../ui/button";
import { DraftInput } from "../ui/draft-input";
import { SecretInput } from "./SecretInput";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { Switch } from "../ui/switch";
import { Textarea } from "../ui/textarea";
import type { ProviderClientDefinition } from "@t3tools/provider-core/client";

export type SettingsFormDefinition = Pick<ProviderClientDefinition, "settingsSchema"> & {
  readonly driverKind?: ProviderClientDefinition["driverKind"];
};
import { SettingsRow } from "./settingsLayout";

export interface ProviderSettingsFieldModel {
  readonly key: string;
  readonly control: ProviderSettingsFormControl;
  readonly label: string;
  readonly description?: string | undefined;
  readonly descriptionLink?: ProviderSettingsFormAnnotation["descriptionLink"];
  readonly placeholder?: string | undefined;
  readonly clearWhenEmpty: "omit" | "persist";
  /** Kept in the server's secret store: a saved value arrives as `SECRET_REDACTED` and never shows. */
  readonly secret?: boolean | undefined;
  readonly defaultBooleanValue?: boolean | undefined;
  /** Whether the field's schema decodes a typed string; one it rejects is never stored. */
  readonly accepts?: ((value: string) => boolean) | undefined;

  readonly options?: ReadonlyArray<ProviderSettingsFormOption> | undefined;
}

function titleizeFieldKey(key: string): string {
  return key
    .replace(/([a-z0-9])([A-Z])/g, "$1 $2")
    .replace(/[-_]+/g, " ")
    .replace(/^./, (char) => char.toUpperCase());
}

function readFieldAnnotations(
  fieldSchema: ProviderClientDefinition["settingsSchema"]["fields"][string],
) {
  return Schema.resolveAnnotationsKey(fieldSchema) ?? Schema.resolveAnnotations(fieldSchema);
}

function readFieldAnnotationString(
  fieldSchema: ProviderClientDefinition["settingsSchema"]["fields"][string],
  key: "title" | "description",
): string | undefined {
  const annotations = readFieldAnnotations(fieldSchema);
  const value = annotations?.[key];
  return typeof value === "string" ? value : undefined;
}

function readProviderSettingsFormAnnotation(
  fieldSchema: ProviderClientDefinition["settingsSchema"]["fields"][string],
): ProviderSettingsFormAnnotation {
  const annotation = readFieldAnnotations(fieldSchema)?.providerSettingsForm;
  return annotation ?? {};
}

function readProviderSettingsFormSchemaAnnotation(
  definition: SettingsFormDefinition,
): ProviderSettingsFormSchemaAnnotation {
  return Schema.resolveAnnotations(definition.settingsSchema)?.providerSettingsFormSchema ?? {};
}

function readFieldBooleanDefault(
  fieldSchema: ProviderClientDefinition["settingsSchema"]["fields"][string],
): boolean | undefined {
  const decodeDefault = Schema.decodeUnknownOption(fieldSchema as Schema.Decoder<unknown>);
  const decoded = decodeDefault(undefined);
  return Option.isSome(decoded) && typeof decoded.value === "boolean" ? decoded.value : undefined;
}

function fieldAcceptsString(
  fieldSchema: ProviderClientDefinition["settingsSchema"]["fields"][string],
): (value: string) => boolean {
  const decode = Schema.decodeUnknownOption(fieldSchema as Schema.Decoder<unknown>);
  return (value) => Option.isSome(decode(value));
}

// Field text authored in contracts and the provider and source-control packages, which the server
// also imports. Keyed by that English; text not listed here shows as authored.
const PACKAGE_FIELD_TEXT: ReadonlyMap<string, string | Msg> = new Map([
  ["Binary path", msg("Binary path")],
  ["Server URL", msg("Server URL")],
  ["Server password", msg("Server password")],
  ["Access token", msg("Access token")],
  ["Atlassian account email", msg("Atlassian account email")],
  ["API token", msg("API token")],
  ["Token", msg({ context: "settings field, an access token" })`Token`],
  ["Path to the OpenCode binary.", msg("Path to the OpenCode binary.")],
  [
    "Leave blank to let T3 Code spawn the server when needed.",
    msg("Leave blank to let T3 Code spawn the server when needed."),
  ],
  ["Stored separately on the host.", msg("Stored separately on the host.")],
  ["Optional", msg({ context: "placeholder of an optional settings field" })`Optional`],
  ["Automatic", msg({ context: "placeholder, chosen automatically when empty" })`Automatic`],
]);

function packageFieldText(text: string, resolve: MessageResolver): string {
  const entry = PACKAGE_FIELD_TEXT.get(text);
  return entry === undefined ? text : resolve(entry);
}

/** An unset select shows, and acts as, its first option. */
function readSelectValue(
  config: unknown,
  key: string,
  options: ReadonlyArray<ProviderSettingsFormOption> | undefined,
): string {
  return readProviderConfigString(config, key) || (options?.[0]?.value ?? "");
}

function hasConfiguredValue(config: unknown, key: string): boolean {
  if (config === null || typeof config !== "object") return false;
  const value = (config as Record<string, unknown>)[key];
  return value !== undefined && value !== "";
}

/**
 * Without a `value`, lists every field. With one, a `visibleWhen` field is hidden only while empty:
 * a leftover value still reaches the server, so it stays visible and clearable.
 */
export function deriveProviderSettingsFields(
  definition: SettingsFormDefinition,
  value?: unknown,
  resolve: MessageResolver = mSource,
): ReadonlyArray<ProviderSettingsFieldModel> {
  const schemaAnnotation = readProviderSettingsFormSchemaAnnotation(definition);
  const orderedKeys = new Map(
    (schemaAnnotation.order ?? []).map((key, index) => [key, index] as const),
  );
  const orderFallbackOffset = orderedKeys.size;

  return Object.keys(definition.settingsSchema.fields)
    .map((key, index) => ({ key, index }))
    .toSorted((left, right) => {
      return (
        (orderedKeys.get(left.key) ?? orderFallbackOffset + left.index) -
        (orderedKeys.get(right.key) ?? orderFallbackOffset + right.index)
      );
    })
    .flatMap(({ key }) => {
      const fieldSchema = definition.settingsSchema.fields[key]!;
      const formAnnotation = readProviderSettingsFormAnnotation(fieldSchema);
      if (formAnnotation.hidden) return [];
      const visibleWhen = formAnnotation.visibleWhen;
      const controller =
        visibleWhen === undefined ? undefined : definition.settingsSchema.fields[visibleWhen.field];
      if (
        visibleWhen !== undefined &&
        value !== undefined &&
        !hasConfiguredValue(value, key) &&
        !visibleWhen.values.includes(
          readSelectValue(
            value,
            visibleWhen.field,
            controller && readProviderSettingsFormAnnotation(controller).options,
          ),
        )
      ) {
        return [];
      }

      const annotatedTitle = readFieldAnnotationString(fieldSchema, "title");
      const annotatedDescription = readFieldAnnotationString(fieldSchema, "description");
      return [
        {
          key,
          control: formAnnotation.control ?? "text",
          label:
            annotatedTitle !== undefined
              ? packageFieldText(annotatedTitle, resolve)
              : titleizeFieldKey(key),
          ...(annotatedDescription !== undefined
            ? { description: packageFieldText(annotatedDescription, resolve) }
            : {}),
          ...(formAnnotation.placeholder !== undefined
            ? { placeholder: packageFieldText(formAnnotation.placeholder, resolve) }
            : {}),
          clearWhenEmpty: formAnnotation.clearWhenEmpty ?? "omit",
          ...(formAnnotation.descriptionLink
            ? {
                descriptionLink: {
                  label: packageFieldText(formAnnotation.descriptionLink.label, resolve),
                  href: formAnnotation.descriptionLink.href,
                },
              }
            : {}),
          ...(isSecretSetting(fieldSchema) ? { secret: true } : {}),
          ...(formAnnotation.control === "switch"
            ? { defaultBooleanValue: readFieldBooleanDefault(fieldSchema) }
            : {}),
          accepts: fieldAcceptsString(fieldSchema),
          ...(formAnnotation.control === "select" && formAnnotation.options
            ? {
                options: formAnnotation.options.map((option) => ({
                  ...option,
                  label: packageFieldText(option.label, resolve),
                })),
              }
            : {}),
        } satisfies ProviderSettingsFieldModel,
      ];
    });
}

let commandArgumentDraftId = 0;
/**
 * Editable rows seeded from a configured value. `seen` is the value the rows
 * were last reconciled against; `lastPublished` is what the rows last sent to
 * the owner, so its echo does not reseed rows (and drop their ids) mid-edit.
 */
export interface RowsDraft<V, R> {
  readonly rows: ReadonlyArray<R>;
  readonly seen: V;
  readonly lastPublished: V | undefined;
}

export function seedRowsDraft<V, R>(
  value: V,
  toRows: (value: V) => ReadonlyArray<R>,
): RowsDraft<V, R> {
  return { rows: toRows(value), seen: value, lastPublished: undefined };
}

/** Reseeds the rows when the configured value changes from outside this editor. */
export function reconcileRowsDraft<V, R>(
  draft: RowsDraft<V, R>,
  incoming: V,
  equal: (left: V, right: V) => boolean,
  toRows: (value: V) => ReadonlyArray<R>,
): RowsDraft<V, R> {
  if (draft.seen === incoming || equal(draft.seen, incoming)) return draft;
  const echo = draft.lastPublished !== undefined && equal(draft.lastPublished, incoming);
  return { rows: echo ? draft.rows : toRows(incoming), seen: incoming, lastPublished: undefined };
}

const makeCommandArgumentDraftRow = (value: string) => ({
  id: `provider-argument-${commandArgumentDraftId++}`,
  value,
});

// A reseed keeps the id of the next unclaimed row with the same value, so another tab's edit
// does not remount a row mid-typing and drop what it holds. A value that lost copies remounts:
// nothing says which copy went, so a deleted row's unfinished edit must not land on a survivor.
export function toCommandArgumentRows(
  args: ReadonlyArray<string>,
  previousRows: ReadonlyArray<{ readonly id: string; readonly value: string }> = [],
) {
  const count = (values: ReadonlyArray<string>, value: string) =>
    values.filter((candidate) => candidate === value).length;
  const previousValues = previousRows.map((row) => row.value);
  const unclaimed = previousRows.filter(
    (row) => count(previousValues, row.value) <= count(args, row.value),
  );
  return args.map((value) => {
    const match = unclaimed.findIndex((row) => row.value === value);
    const [previous] = match < 0 ? [] : unclaimed.splice(match, 1);
    return previous === undefined ? makeCommandArgumentDraftRow(value) : { id: previous.id, value };
  });
}

function readProviderConfigString(config: unknown, key: string): string {
  if (config === null || typeof config !== "object") return "";
  const value = (config as Record<string, unknown>)[key];
  return typeof value === "string" ? value : "";
}

function readProviderConfigBoolean(config: unknown, key: string, defaultValue = false): boolean {
  if (config === null || typeof config !== "object") return defaultValue;
  const value = (config as Record<string, unknown>)[key];
  return typeof value === "boolean" ? value : defaultValue;
}

export function nextProviderConfigWithFieldValue(
  config: unknown,
  field: ProviderSettingsFieldModel,
  value: string | boolean | SecretReference,
): Record<string, unknown> | undefined {
  const base: Record<string, unknown> =
    config !== null && typeof config === "object" ? { ...(config as Record<string, unknown>) } : {};

  if (typeof value === "object") {
    base[field.key] = value;
    return base;
  }

  if (typeof value === "boolean") {
    const emptyBooleanValue = field.defaultBooleanValue ?? false;
    if (field.clearWhenEmpty === "omit" && value === emptyBooleanValue) {
      delete base[field.key];
    } else {
      base[field.key] = value;
    }
    return Object.keys(base).length > 0 ? base : undefined;
  }

  const trimmed = value.trim();
  if (field.clearWhenEmpty === "omit" && trimmed.length === 0) {
    delete base[field.key];
  } else if (field.accepts?.(value) !== false) {
    base[field.key] = value;
  }
  return Object.keys(base).length > 0 ? base : undefined;
}

interface ProviderSettingsFormProps {
  readonly definition: SettingsFormDefinition;
  readonly value: unknown;
  readonly idPrefix: string;
  readonly onChange: (nextConfig: Record<string, unknown> | undefined) => void;
  /** Config keys an administrator's policy pins, shown inert with the reason. */
  readonly managed?: { readonly keys: ReadonlySet<string>; readonly reason: string } | undefined;
  readonly environmentId?: EnvironmentId | undefined;
}

function ProviderSettingsSelect({
  field,
  value,
  inputId,
  size,
  className,
  onChange,
}: {
  readonly field: ProviderSettingsFieldModel;
  readonly value: unknown;
  readonly inputId: string;
  readonly size: "sm" | "xs";
  readonly className?: string | undefined;
  readonly onChange: ProviderSettingsFormProps["onChange"];
}) {
  const options = field.options ?? [];
  const fallback = options[0]?.value ?? "";
  const current = readSelectValue(value, field.key, options);
  const label = options.find((option) => option.value === current)?.label ?? current;
  return (
    <Select
      value={current}
      onValueChange={(next) => {
        if (typeof next !== "string") return;
        onChange(nextProviderConfigWithFieldValue(value, field, next === fallback ? "" : next));
      }}
    >
      <SelectTrigger id={inputId} size={size} className={className} aria-label={field.label}>
        <SelectValue>{label}</SelectValue>
      </SelectTrigger>
      <SelectPopup align="start" alignItemWithTrigger={false}>
        {options.map((option) => (
          <SelectItem key={option.value} value={option.value}>
            {option.label}
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  );
}

function ProviderSettingsTextInput({
  field,
  value,
  inputId,
  descriptionId,
  onChange,
}: {
  readonly field: ProviderSettingsFieldModel;
  readonly value: unknown;
  readonly inputId: string;
  readonly descriptionId: string | undefined;
  readonly onChange: ProviderSettingsFormProps["onChange"];
}) {
  const persisted = readProviderConfigString(value, field.key);
  const [rejectedState, setRejectedState] = useState<{
    readonly persisted: string;
    readonly value: string;
  } | null>(null);
  const rejected =
    rejectedState !== null && rejectedState.persisted === persisted ? rejectedState.value : null;
  if (rejectedState !== null && rejected === null) {
    setRejectedState(null);
  }
  return (
    <div className="flex w-full min-w-0 flex-col gap-1 @min-[32rem]/settings-row:w-56">
      <DraftInput
        dir="ltr"
        id={inputId}
        aria-describedby={descriptionId}
        size="sm"
        className="w-full max-w-full"
        type={field.control === "password" ? "password" : undefined}
        autoComplete={field.control === "password" ? "off" : undefined}
        value={rejected ?? persisted}
        placeholder={field.placeholder}
        onCommit={(next) => {
          const clears = field.clearWhenEmpty === "omit" && next.trim().length === 0;
          if (!clears && field.accepts?.(next) === false) {
            setRejectedState({ persisted, value: next });
            return;
          }
          setRejectedState(null);
          onChange(nextProviderConfigWithFieldValue(value, field, next));
        }}
        aria-invalid={rejected !== null || undefined}
        spellCheck={false}
      />
      {rejected !== null ? (
        <p role="alert" className="text-2xs text-destructive">
          <T>Enter a valid value. It was not saved.</T>
        </p>
      ) : null}
    </div>
  );
}

interface ProviderSettingsFieldRowProps {
  readonly field: ProviderSettingsFieldModel;
  readonly value: unknown;
  readonly idPrefix: string;
  readonly onChange: ProviderSettingsFormProps["onChange"];
  readonly managedReason?: string | undefined;
  readonly environmentId: EnvironmentId | undefined;
}

function ProviderSettingsFieldRow({
  field,
  value,
  idPrefix,
  onChange,
  managedReason,
}: ProviderSettingsFieldRowProps) {
  const gt = useGT();
  const inputId = `${idPrefix}-${field.key}`;
  const descriptionContent =
    field.description || field.descriptionLink ? (
      <>
        {field.description}
        {field.descriptionLink ? (
          <>
            {" "}
            <InlineButton
              render={
                <a href={field.descriptionLink.href} target="_blank" rel="noreferrer noopener" />
              }
            >
              {field.descriptionLink.label}
            </InlineButton>
          </>
        ) : null}
      </>
    ) : null;

  const descriptionId = descriptionContent ? `${inputId}-description` : undefined;
  const secretConfigured =
    field.secret === true && readProviderConfigString(value, field.key).length > 0;
  const control =
    field.control === "switch" ? (
      <Switch
        checked={readProviderConfigBoolean(value, field.key, field.defaultBooleanValue)}
        onCheckedChange={(checked) =>
          onChange(nextProviderConfigWithFieldValue(value, field, Boolean(checked)))
        }
        aria-label={field.label}
        aria-describedby={descriptionId}
      />
    ) : field.control === "select" ? (
      <ProviderSettingsSelect
        field={field}
        value={value}
        inputId={inputId}
        size="sm"
        className="w-full max-w-full @min-[32rem]/settings-row:w-56"
        onChange={onChange}
      />
    ) : field.control === "textarea" ? (
      <Textarea
        dir="ltr"
        id={inputId}
        aria-describedby={descriptionId}
        className="w-full max-w-full @min-[32rem]/settings-row:w-[min(24rem,50cqw)]"
        value={readProviderConfigString(value, field.key)}
        onChange={(event) =>
          onChange(nextProviderConfigWithFieldValue(value, field, event.target.value))
        }
        placeholder={field.placeholder}
        spellCheck={false}
      />
    ) : field.secret ? (
      <div className="flex w-full min-w-0 items-center gap-2 @min-[32rem]/settings-row:w-56">
        <SecretInput
          id={inputId}
          aria-describedby={descriptionId}
          size="sm"
          className="min-w-0 flex-1"
          configured={secretConfigured}
          value=""
          onCommit={(next) => onChange(nextProviderConfigWithFieldValue(value, field, next))}
        />
        {secretConfigured ? (
          <Button
            type="button"
            size="icon-sm"
            variant="ghost-destructive"
            onClick={() => onChange(nextProviderConfigWithFieldValue(value, field, ""))}
            aria-label={gt`Clear ${{ field: field.label }}`}
          >
            <XIcon className="size-3.5" />
          </Button>
        ) : null}
      </div>
    ) : (
      <ProviderSettingsTextInput
        field={field}
        value={value}
        inputId={inputId}
        descriptionId={descriptionId}
        onChange={onChange}
      />
    );

  return (
    <SettingsRow
      title={
        field.control === "switch" ? field.label : <label htmlFor={inputId}>{field.label}</label>
      }
      description={
        descriptionContent ? <span id={descriptionId}>{descriptionContent}</span> : undefined
      }
      control={control}
      managed={managedReason}
    />
  );
}

export function ProviderSettingsForm({
  definition,
  value,
  idPrefix,
  onChange,
  managed,
  environmentId,
}: ProviderSettingsFormProps) {
  const resolve = useMessages();
  const fields = deriveProviderSettingsFields(definition, value ?? {}, resolve);

  if (fields.length === 0) {
    return null;
  }

  return (
    <>
      {fields.map((field) => (
        <ProviderSettingsFieldRow
          key={field.key}
          field={field}
          value={value}
          idPrefix={idPrefix}
          onChange={onChange}
          managedReason={managed?.keys.has(field.key) ? managed.reason : undefined}
          environmentId={environmentId}
        />
      ))}
    </>
  );
}
