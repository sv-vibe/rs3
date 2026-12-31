import { useAtomValue } from "@effect/atom-react";
import {
  addNodeStep,
  environmentAtSshAddress,
  hostKeyFingerprintCommand,
  suggestedSshAddress,
} from "@rs3/client-runtime/state/node-group";
import {
  atomCommandFailureMessage,
  type AtomCommandResult,
  isAtomCommandInterrupted,
  squashAtomCommandFailure,
} from "@rs3/client-runtime/state/runtime";
import {
  EnvironmentId,
  type NodeGroupEnrolment,
  NodeGroupError,
  type NodeGroupNodeCheck,
  type NodeGroupState,
  parsePeerSshAddress,
} from "@rs3/contracts";
import * as Redacted from "effect/Redacted";
import * as Schema from "effect/Schema";
import { useMessages } from "gt-react";
import { type ReactNode, useId, useRef, useState } from "react";

import { type EnvironmentPresentation, useEnvironments } from "~/state/environments";
import { canBeNode, nodeGroupEnvironment } from "~/state/nodeGroup";
import { useAtomCommand } from "~/state/use-atom-command";
import { textDirection } from "~/textDirection";
import { CommandBlock } from "../CommandBlock";
import { Button } from "../ui/button";
import {
  Dialog,
  DialogClose,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogPanel,
  DialogPopup,
  DialogTitle,
} from "../ui/dialog";
import { Input } from "../ui/input";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { SecretInput } from "./SecretInput";

const ANOTHER_MACHINE = "another-machine";
const isNodeGroupError = Schema.is(NodeGroupError);

type Step =
  | { readonly kind: "address" }
  | {
      readonly kind: "confirm" | "password" | "command";
      readonly check: NodeGroupNodeCheck;
    };

export function AddNodeDialog({
  host,
  group,
  open,
  onOpenChange,
}: {
  readonly host: EnvironmentPresentation;
  readonly group: NonNullable<NodeGroupState["group"]>;
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}) {
  const openingRef = useRef(0);
  const handleOpenChange = (next: boolean) => {
    openingRef.current += 1;
    onOpenChange(next);
  };
  return (
    <Dialog open={open} onOpenChange={handleOpenChange}>
      <DialogPopup>
        {/* Mounted per opening, so a typed password goes with the dialog. */}
        {open ? (
          <AddNodeForm
            host={host}
            group={group}
            startWork={() => {
              const opening = openingRef.current;
              return () => openingRef.current === opening;
            }}
            onDone={() => handleOpenChange(false)}
          />
        ) : null}
      </DialogPopup>
    </Dialog>
  );
}

function AddNodeForm({
  host,
  group,
  startWork,
  onDone,
}: {
  readonly host: EnvironmentPresentation;
  readonly group: NonNullable<NodeGroupState["group"]>;
  /** Returns whether the dialog that started the work is still the one on screen. */
  readonly startWork: () => () => boolean;
  readonly onDone: () => void;
}) {
  const { environmentId } = host;
  const m = useMessages();
  const addressId = useId();
  const passwordId = useId();
  const checkNode = useAtomCommand(nodeGroupEnvironment.checkNode, { reportFailure: false });
  // The failure cause can hold the request, and with it the password: keep it out of the console.
  const addNode = useAtomCommand(nodeGroupEnvironment.addNode, {
    reportFailure: false,
    reportDefect: false,
  });
  const addConnectedNode = useAtomCommand(nodeGroupEnvironment.addConnectedNode, {
    reportFailure: false,
  });
  const { environments } = useEnvironments();
  const candidates = environments.filter(
    (environment) =>
      canBeNode(environment) &&
      group.members.every((member) => member.environmentId !== environment.environmentId),
  );
  const [picked, setPicked] = useState<EnvironmentId | null>(null);
  const [address, setAddress] = useState("");
  const [step, setStep] = useState<Step>({ kind: "address" });
  const [password, setPassword] = useState("");
  const [busy, setBusy] = useState<"checking" | "adding" | null>(null);
  const [error, setError] = useState<string | null>(null);
  // The machine whose own server could not let this group in, so SSH is asked next.
  const [appFailedFor, setAppFailedFor] = useState<EnvironmentId | null>(null);
  const connected =
    candidates.find((candidate) => candidate.environmentId === picked) ??
    environmentAtSshAddress(address, candidates);
  const connectedId = connected?.environmentId ?? null;
  const mayAuthorize = useAtomValue(nodeGroupEnvironment.authorize.permissionAtom(connectedId));
  const viaApp = mayAuthorize && connectedId !== null && connectedId !== appFailedFor;

  const failureText = (result: AtomCommandResult<unknown, unknown> & { _tag: "Failure" }) =>
    isAtomCommandInterrupted(result)
      ? "The connection was lost before the answer came. Look at the list of nodes before you try again."
      : atomCommandFailureMessage(result, m);

  const settle = (
    result: AtomCommandResult<unknown, unknown>,
    isCurrent: () => boolean,
    onFailure: (reason: NodeGroupError["reason"] | null) => void,
  ) => {
    if (result._tag === "Success") {
      if (isCurrent()) onDone();
      return;
    }
    const message = failureText(result);
    if (!isCurrent()) {
      toastManager.add(
        stackedThreadToast({
          type: "error",
          title: `Could not add ${address.trim()}`,
          description: message,
          data: { fullDescription: true },
        }),
      );
      return;
    }
    const failure = squashAtomCommandFailure(result);
    setBusy(null);
    setError(message);
    onFailure(isNodeGroupError(failure) ? failure.reason : null);
  };

  const add = async (check: NodeGroupNodeCheck, enrolment: NodeGroupEnrolment) => {
    const isCurrent = startWork();
    setBusy("adding");
    setError(null);
    const result = await addNode({
      environmentId,
      input: { address: check.address, enrolment },
    });
    settle(result, isCurrent, (reason) => {
      setPassword("");
      // What was confirmed no longer holds.
      if (reason === "host_key_changed") setStep({ kind: "address" });
    });
  };

  const addThroughApp = async (check: NodeGroupNodeCheck, nodeEnvironmentId: EnvironmentId) => {
    const isCurrent = startWork();
    setBusy("adding");
    setError(null);
    const result = await addConnectedNode({
      environmentId,
      nodeEnvironmentId,
      address: check.address,
    });
    settle(result, isCurrent, (reason) => {
      if (reason !== "already_in_group" && reason !== "already_member") {
        setAppFailedFor(nodeEnvironmentId);
      }
    });
  };

  const proceed = (check: NodeGroupNodeCheck, confirmed: boolean) => {
    const next = addNodeStep(check, { viaApp, confirmed });
    if (next === "ready") return void add(check, { type: "ssh", hostKey: check.hostKey.key });
    if (next === "app" && connectedId !== null) return void addThroughApp(check, connectedId);
    if (next !== "app") setStep({ kind: next, check });
  };

  const check = async () => {
    if (parsePeerSshAddress(address) === null) {
      setError("Enter an SSH address such as user@host or user@host:22.");
      return;
    }
    const isCurrent = startWork();
    setBusy("checking");
    setError(null);
    const result = await checkNode({ environmentId, input: { address: address.trim() } });
    if (!isCurrent()) return;
    setBusy(null);
    if (result._tag === "Failure") return setError(failureText(result));
    proceed(result.value, false);
  };

  const submit = () => {
    if (busy !== null) return;
    switch (step.kind) {
      case "address":
        return void check();
      case "confirm":
        return proceed(step.check, true);
      case "command":
        return void add(step.check, { type: "ssh", hostKey: step.check.hostKey.key });
      case "password":
        return void add(step.check, {
          type: "password",
          hostKey: step.check.hostKey.key,
          password: Redacted.make(password),
        });
    }
  };

  const back = () => {
    setStep({ kind: "address" });
    setPassword("");
    setError(null);
  };

  const errorText =
    error === null ? null : (
      <p role="alert" className="wrap-anywhere text-sm text-destructive">
        {error}
        {step.kind === "address" && appFailedFor !== null && appFailedFor === connectedId
          ? " Continue to sign in over SSH instead."
          : null}
      </p>
    );

  return (
    <form
      className="flex min-h-0 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        submit();
      }}
    >
      <DialogHeader>
        <DialogTitle>
          {step.kind === "address"
            ? "Add node"
            : step.kind === "confirm"
              ? "Is this the right machine?"
              : step.kind === "password"
                ? "Sign in once"
                : "Let this group in"}
        </DialogTitle>
        <DialogDescription>
          {step.kind === "address" ? (
            <>
              <bdi>{host.label}</bdi> signs in there over SSH. Agents on every node of{" "}
              <bdi>{group.name}</bdi> can then work on the new one with full access, and its agents
              on them.
            </>
          ) : step.kind === "confirm" ? (
            <>
              <bdi>{host.label}</bdi> has not connected to <Address value={step.check.address} />{" "}
              before. Compare the fingerprint before you go on.
            </>
          ) : step.kind === "password" ? (
            <>
              The password for <Address value={step.check.address} /> is used once, to let the
              group's nodes in with their own keys. rs3 does not store it.
            </>
          ) : (
            <>
              {step.check.signIn === "command" ? (
                <>
                  <Address value={step.check.address} /> takes no password. Run this command there,
                </>
              ) : (
                <>
                  Run this command on <Address value={step.check.address} />,
                </>
              )}{" "}
              as the user rs3 runs as, then continue.
            </>
          )}
        </DialogDescription>
      </DialogHeader>
      <DialogPanel>
        {step.kind === "address" ? (
          <>
            {candidates.length === 0 ? null : (
              <Field label="Machine">
                <Select
                  value={picked ?? ANOTHER_MACHINE}
                  disabled={busy !== null}
                  onValueChange={(value) => {
                    const candidate = candidates.find((entry) => entry.environmentId === value);
                    setPicked(candidate?.environmentId ?? null);
                    setAddress(
                      candidate === undefined ? "" : (suggestedSshAddress(candidate.entry) ?? ""),
                    );
                    setError(null);
                  }}
                >
                  <SelectTrigger aria-label="Machine">
                    <SelectValue>
                      {(value: string) => {
                        const label = candidates.find(
                          (entry) => entry.environmentId === value,
                        )?.label;
                        return label === undefined ? (
                          "Another machine"
                        ) : (
                          <span dir={textDirection(label)}>{label}</span>
                        );
                      }}
                    </SelectValue>
                  </SelectTrigger>
                  <SelectPopup alignItemWithTrigger={false}>
                    <SelectItem value={ANOTHER_MACHINE}>Another machine</SelectItem>
                    {candidates.map((candidate) => (
                      <SelectItem key={candidate.environmentId} value={candidate.environmentId}>
                        <span dir={textDirection(candidate.label)}>{candidate.label}</span>
                      </SelectItem>
                    ))}
                  </SelectPopup>
                </Select>
              </Field>
            )}
            <Field
              label="SSH address"
              htmlFor={addressId}
              hint={
                <>
                  A name or address <bdi>{host.label}</bdi> can reach, or an alias from its SSH
                  config.
                </>
              }
            >
              <Input
                id={addressId}
                font="mono"
                value={address}
                onChange={(event) => {
                  setAddress(event.target.value);
                  setError(null);
                }}
                placeholder="user@host"
                disabled={busy !== null}
                spellCheck={false}
                autoCapitalize="off"
                autoComplete="off"
                autoFocus
              />
            </Field>
          </>
        ) : step.kind === "confirm" ? (
          <>
            <Field label="Fingerprint it answers with">
              <p
                className="rounded-lg border border-border bg-muted/50 px-3 py-2.5 font-mono text-sm break-all"
                dir="ltr"
              >
                {step.check.hostKey.fingerprint}
              </p>
            </Field>
            <Field label="Prints the right one on the machine itself">
              <CommandBlock command={hostKeyFingerprintCommand(step.check.hostKey.key)} />
            </Field>
          </>
        ) : step.kind === "password" ? (
          <>
            <Field label="Password" htmlFor={passwordId}>
              <SecretInput
                id={passwordId}
                value={password}
                onChange={(event) => setPassword(event.target.value)}
                placeholder="Password"
                disabled={busy !== null}
                autoFocus
              />
            </Field>
            {step.check.command === null ? null : (
              <Button
                type="button"
                size="xs"
                variant="outline"
                disabled={busy !== null}
                onClick={() => {
                  setPassword("");
                  setError(null);
                  setStep({ kind: "command", check: step.check });
                }}
              >
                Run a command there instead
              </Button>
            )}
          </>
        ) : step.check.command === null ? null : (
          <CommandBlock command={step.check.command} wrap />
        )}
        {errorText}
        {busy === "adding" ? (
          <p role="status" className="text-sm text-muted-foreground">
            Starting rs3 there if needed and linking both machines. This can take a minute, and goes
            on if you close this.
          </p>
        ) : null}
      </DialogPanel>
      <DialogFooter>
        {step.kind === "address" ? (
          <DialogClose render={<Button type="button" variant="outline" />}>
            {busy === "adding" ? "Close" : "Cancel"}
          </DialogClose>
        ) : (
          // Focused on the question, so a second Enter never confirms an unread fingerprint.
          <Button
            key={step.kind}
            type="button"
            variant="outline"
            disabled={busy !== null}
            autoFocus={step.kind === "confirm"}
            onClick={back}
          >
            Back
          </Button>
        )}
        <Button
          type="submit"
          disabled={
            busy !== null ||
            (step.kind === "address" && address.trim() === "") ||
            (step.kind === "password" && password === "")
          }
        >
          {busy === "checking"
            ? "Checking…"
            : busy === "adding"
              ? "Adding…"
              : step.kind === "address"
                ? "Continue"
                : step.kind === "confirm"
                  ? "It matches"
                  : step.kind === "password"
                    ? "Add node"
                    : "I ran it"}
        </Button>
      </DialogFooter>
    </form>
  );
}

function Address({ value }: { readonly value: string }) {
  return (
    <span className="font-mono text-foreground wrap-anywhere" dir="ltr">
      {value}
    </span>
  );
}

function Field({
  label,
  htmlFor,
  hint,
  children,
}: {
  readonly label: string;
  readonly htmlFor?: string;
  readonly hint?: ReactNode;
  readonly children: ReactNode;
}) {
  const labelClassName = "block text-xs font-medium text-foreground";
  return (
    <div className="space-y-1.5">
      {htmlFor === undefined ? (
        <p className={labelClassName}>{label}</p>
      ) : (
        <label htmlFor={htmlFor} className={labelClassName}>
          {label}
        </label>
      )}
      {children}
      {hint === undefined ? null : <p className="text-xs text-muted-foreground">{hint}</p>}
    </div>
  );
}
