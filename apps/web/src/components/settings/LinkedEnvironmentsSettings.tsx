import { useAtomValue } from "@effect/atom-react";
import { type NodeGroupPair, nodeGroupPairs } from "@rs3/client-runtime/state/node-group";
import {
  atomCommandFailureMessage,
  isAtomCommandInterrupted,
} from "@rs3/client-runtime/state/runtime";
import {
  type EnvironmentId,
  type NodeGroupMemberState,
  type NodeGroupState,
  parsePeerSshAddress,
} from "@rs3/contracts";
import { useMessages } from "gt-react";
import { EllipsisIcon, PlusIcon } from "lucide-react";
import { type ReactNode, useId, useState } from "react";

import { requestConfirmDialog } from "~/confirmDialog";
import { type EnvironmentPresentation, useEnvironments } from "~/state/environments";
import { nodeGroupEnvironment, useNodeGroupHosts } from "~/state/nodeGroup";
import { useEnvironmentQuery } from "~/state/query";
import { useAtomCommand } from "~/state/use-atom-command";
import { textDirection } from "~/textDirection";
import { ConnectionStatusDot } from "../ConnectionStatusDot";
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
import { Menu, MenuItem, MenuPopup, MenuTrigger } from "../ui/menu";
import { Select, SelectItem, SelectPopup, SelectTrigger, SelectValue } from "../ui/select";
import { stackedThreadToast, toastManager } from "../ui/toast";
import { AddNodeDialog } from "./AddNodeDialog";
import { ITEM_ROW_CLASSNAME, ITEM_ROW_INNER_CLASSNAME } from "./itemRows";
import { SettingsRow, SettingsSection } from "./settingsLayout";
import { useSearchableSetting } from "./settingsSearch";

const NODE_GROUP_NAME_MAX_LENGTH = 64;

type Group = NonNullable<NodeGroupState["group"]>;

const failureToast = (title: string, description: string) =>
  toastManager.add(
    // The server says what to do about it, and that can come last.
    stackedThreadToast({ type: "error", title, description, data: { fullDescription: true } }),
  );

/** The group of nodes one connected machine is in, as that machine sees it. */
export function LinkedEnvironmentsSettings() {
  const { hosts, preferred } = useNodeGroupHosts();
  const [chosen, setChosen] = useState<EnvironmentId | null>(null);
  const host = hosts.find(({ environmentId }) => environmentId === chosen) ?? preferred;
  if (host === null) return null;
  return (
    <NodeGroupSection
      key={host.environmentId}
      host={host}
      picker={
        hosts.length > 1 ? (
          <HostPicker hosts={hosts} value={host.environmentId} onChange={setChosen} />
        ) : null
      }
    />
  );
}

function HostPicker({
  hosts,
  value,
  onChange,
}: {
  readonly hosts: ReadonlyArray<EnvironmentPresentation>;
  readonly value: EnvironmentId;
  readonly onChange: (environmentId: EnvironmentId) => void;
}) {
  return (
    <Select
      value={value}
      onValueChange={(next) => {
        if (next !== null) onChange(next);
      }}
    >
      <SelectTrigger size="xs" className="w-auto max-w-56" aria-label="Show the group as seen from">
        <SelectValue>
          {(environmentId: EnvironmentId) => (
            <>
              Seen from{" "}
              <bdi>{hosts.find((host) => host.environmentId === environmentId)?.label}</bdi>
            </>
          )}
        </SelectValue>
      </SelectTrigger>
      <SelectPopup align="end" alignItemWithTrigger={false}>
        {hosts.map(({ environmentId, label }) => (
          <SelectItem key={environmentId} value={environmentId}>
            <span className="truncate" dir={textDirection(label)}>
              {label}
            </span>
          </SelectItem>
        ))}
      </SelectPopup>
    </Select>
  );
}

function NodeGroupSection({
  host,
  picker,
}: {
  readonly host: EnvironmentPresentation;
  readonly picker: ReactNode;
}) {
  const { environmentId } = host;
  const search = useSearchableSetting()("linked-environments");
  const state = useEnvironmentQuery(nodeGroupEnvironment.state({ environmentId, input: {} }));
  const canAdd = useAtomValue(nodeGroupEnvironment.addNode.permissionAtom(environmentId));
  const [adding, setAdding] = useState(false);
  const group = state.data?.group ?? null;
  const unavailable = state.data?.unavailable ?? null;
  const mayAdd = canAdd && group !== null && unavailable === null;
  return (
    <SettingsSection
      id={search.id}
      title={
        group === null ? (
          search.title
        ) : (
          <>
            {search.title} · <bdi>{group.name}</bdi>
          </>
        )
      }
      headerAction={
        picker !== null || mayAdd ? (
          <div className="flex flex-wrap items-center justify-end gap-2">
            {picker}
            {mayAdd ? (
              <Button size="xs" onClick={() => setAdding(true)}>
                <PlusIcon className="size-3" />
                Add node
              </Button>
            ) : null}
          </div>
        ) : null
      }
    >
      {state.data === null ? (
        state.error === null ? (
          <SettingsRow title="Loading the node group…" role="status" />
        ) : (
          <SettingsRow title="Could not load the node group" description={state.error} />
        )
      ) : (
        <>
          {unavailable === null ? null : (
            <SettingsRow title="Node groups are off here" description={unavailable} />
          )}
          {group !== null ? (
            <GroupRows host={host} group={group} changeable={unavailable === null} />
          ) : unavailable === null ? (
            <CreateGroupRow host={host} />
          ) : null}
        </>
      )}
      {group === null ? null : (
        <AddNodeDialog host={host} group={group} open={adding} onOpenChange={setAdding} />
      )}
    </SettingsSection>
  );
}

function CreateGroupRow({ host }: { readonly host: EnvironmentPresentation }) {
  const { environmentId, label } = host;
  const m = useMessages();
  const canCreate = useAtomValue(nodeGroupEnvironment.create.permissionAtom(environmentId));
  const create = useAtomCommand(nodeGroupEnvironment.create, { reportFailure: false });
  const [name, setName] = useState("");
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    if (busy || name.trim() === "") return;
    setBusy(true);
    const result = await create({ environmentId, input: { name: name.trim() } });
    setBusy(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      failureToast("Could not create the group", atomCommandFailureMessage(result, m));
    }
  };
  return (
    <SettingsRow
      title={
        <>
          <bdi>{label}</bdi> is in no group
        </>
      }
      description="In a group of Linux machines, agents see every machine's load, start helpers there and can ask to move a thread. To join an existing group, add this machine from one of its nodes."
      control={
        canCreate ? (
          <form
            className="flex items-center gap-2"
            onSubmit={(event) => {
              event.preventDefault();
              void submit();
            }}
          >
            <div className="w-40">
              <Input
                size="sm"
                aria-label="Group name"
                placeholder="Group name"
                value={name}
                maxLength={NODE_GROUP_NAME_MAX_LENGTH}
                disabled={busy}
                onChange={(event) => setName(event.target.value)}
              />
            </div>
            <Button size="sm" type="submit" disabled={busy || name.trim() === ""}>
              {busy ? "Creating…" : "Create group"}
            </Button>
          </form>
        ) : null
      }
    />
  );
}

/** Whose address the dialog changes: how all others reach `to`, or how `from` alone does. */
interface AddressTarget {
  readonly from: EnvironmentId | null;
  readonly to: EnvironmentId;
  readonly address: string;
  readonly ownAddress: boolean;
}

function GroupRows({
  host,
  group,
  changeable,
}: {
  readonly host: EnvironmentPresentation;
  readonly group: Group;
  readonly changeable: boolean;
}) {
  const { environmentId } = host;
  const canSetAddress = useAtomValue(nodeGroupEnvironment.setAddress.permissionAtom(environmentId));
  const { environments } = useEnvironments();
  const [addressTarget, setAddressTarget] = useState<AddressTarget | null>(null);
  const versions = new Map(
    environments.map((environment) => [
      environment.environmentId,
      environment.serverConfig?.environment.serverVersion ?? null,
    ]),
  );
  const labelOf = (id: EnvironmentId) =>
    group.members.find((member) => member.environmentId === id)?.label ?? id;
  const onChangeAddress = changeable && canSetAddress ? setAddressTarget : null;
  return (
    <>
      {group.members.map((member) => (
        <MemberRow
          key={member.environmentId}
          host={host}
          member={member}
          groupName={group.name}
          version={versions.get(member.environmentId) ?? null}
          changeable={changeable}
          onChangeAddress={onChangeAddress}
        />
      ))}
      {nodeGroupPairs(group).map((pair) => (
        <PairRow
          key={`${pair.from}\n${pair.to}`}
          pair={pair}
          fromLabel={labelOf(pair.from)}
          toLabel={labelOf(pair.to)}
          onChangeAddress={onChangeAddress}
        />
      ))}
      <AddressDialog
        environmentId={environmentId}
        target={addressTarget}
        labelOf={labelOf}
        onClose={() => setAddressTarget(null)}
      />
    </>
  );
}

const memberStatus = {
  here: { text: "This node", dot: "bg-success" },
  online: { text: "Online", dot: "bg-success" },
  connecting: { text: "Connecting…", dot: "bg-warning" },
  offline: { text: "Offline", dot: "bg-muted-foreground/40" },
} as const satisfies Record<
  NodeGroupMemberState["status"],
  { readonly text: string; readonly dot: string }
>;

function MemberRow({
  host,
  member,
  groupName,
  version,
  changeable,
  onChangeAddress,
}: {
  readonly host: EnvironmentPresentation;
  readonly member: NodeGroupMemberState;
  readonly groupName: string;
  readonly version: string | null;
  readonly changeable: boolean;
  readonly onChangeAddress: ((target: AddressTarget) => void) | null;
}) {
  const { environmentId } = host;
  const m = useMessages();
  const canRemove = useAtomValue(nodeGroupEnvironment.removeNode.permissionAtom(environmentId));
  const canLeave = useAtomValue(nodeGroupEnvironment.leave.permissionAtom(environmentId));
  const removeNode = useAtomCommand(nodeGroupEnvironment.removeNode, { reportFailure: false });
  const leave = useAtomCommand(nodeGroupEnvironment.leave, { reportFailure: false });
  const [busy, setBusy] = useState(false);
  const here = member.status === "here";
  const status = memberStatus[member.status];
  // Leaving stays possible while a policy turns groups off.
  const mayRemove = here ? canLeave : canRemove && changeable;

  const remove = async () => {
    const confirmed = await (requestConfirmDialog(
      here
        ? `Leave ${groupName}?\n${member.label} and the other nodes can no longer work on each other. Projects, threads and files stay where they are.`
        : `Remove ${member.label} from ${groupName}?\nIt and the other nodes can no longer work on each other. Projects, threads and files stay where they are.${member.status === "offline" ? " It is offline and hears of this when it is back." : ""}`,
      { variant: "destructive" },
    ) ?? Promise.resolve(false));
    if (!confirmed) return;
    setBusy(true);
    const result = here
      ? await leave({ environmentId, input: {} })
      : await removeNode({ environmentId, input: { environmentId: member.environmentId } });
    setBusy(false);
    if (result._tag === "Failure" && !isAtomCommandInterrupted(result)) {
      failureToast(
        here ? "Could not leave the group" : `Could not remove ${member.label}`,
        atomCommandFailureMessage(result, m),
      );
    }
  };

  return (
    <div className={ITEM_ROW_CLASSNAME}>
      <div className="flex items-center justify-between gap-3">
        <div className="min-w-0 flex-1 space-y-1">
          <div className="flex min-h-5 items-center gap-1.5">
            <ConnectionStatusDot dotClassName={status.dot} />
            <h3
              className="truncate text-sm font-medium text-foreground"
              dir={textDirection(member.label)}
            >
              {member.label}
            </h3>
          </div>
          <p className="text-xs text-muted-foreground">
            {[
              busy ? (here ? "Leaving…" : "Removing…") : status.text,
              version === null ? null : `rs3 ${version}`,
              member.upToDate ? null : "Does not have the latest change to the group yet",
            ]
              .filter((part) => part !== null)
              .join(" · ")}
          </p>
          <p className="truncate font-mono text-xs text-muted-foreground/80" dir="ltr">
            {member.address}
          </p>
        </div>
        {onChangeAddress !== null || mayRemove ? (
          <Menu>
            <MenuTrigger
              render={
                <Button
                  size="icon-xs"
                  variant="ghost-muted"
                  disabled={busy}
                  aria-label={`More actions for ${member.label}`}
                />
              }
            >
              <EllipsisIcon className="size-3.5" />
            </MenuTrigger>
            <MenuPopup align="end">
              {onChangeAddress === null ? null : (
                <MenuItem
                  onClick={() =>
                    onChangeAddress({
                      from: null,
                      to: member.environmentId,
                      address: member.address,
                      ownAddress: false,
                    })
                  }
                >
                  Change address…
                </MenuItem>
              )}
              {mayRemove ? (
                <MenuItem variant="destructive" onClick={() => void remove()}>
                  {here ? "Leave group…" : "Remove from group…"}
                </MenuItem>
              ) : null}
            </MenuPopup>
          </Menu>
        ) : null}
      </div>
    </div>
  );
}

function PairRow({
  pair,
  fromLabel,
  toLabel,
  onChangeAddress,
}: {
  readonly pair: NodeGroupPair;
  readonly fromLabel: string;
  readonly toLabel: string;
  readonly onChangeAddress: ((target: AddressTarget) => void) | null;
}) {
  const { failing } = pair;
  return (
    <div className={ITEM_ROW_CLASSNAME}>
      <div className={ITEM_ROW_INNER_CLASSNAME}>
        <div className="min-w-0 flex-1 space-y-1">
          <h3 className="text-sm font-medium text-foreground">
            <bdi>{fromLabel}</bdi> {failing === null ? "has its own address for" : "does not reach"}{" "}
            <bdi>{toLabel}</bdi>
          </h3>
          {failing === null ? null : (
            <p className="wrap-anywhere text-xs text-destructive">
              {failing.failure?.message ?? "The link failed."}
              {failing.status === "connecting" ? " Trying again…" : null}
            </p>
          )}
          <p className="truncate font-mono text-xs text-muted-foreground/80" dir="ltr">
            {pair.address}
          </p>
        </div>
        {onChangeAddress === null ? null : (
          <Button
            size="xs"
            variant="outline"
            onClick={() =>
              onChangeAddress({
                from: pair.from,
                to: pair.to,
                address: pair.address,
                ownAddress: pair.ownAddress,
              })
            }
          >
            {pair.ownAddress ? "Change address" : "Use another address"}
          </Button>
        )}
      </div>
    </div>
  );
}

function AddressDialog({
  environmentId,
  target,
  labelOf,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly target: AddressTarget | null;
  readonly labelOf: (environmentId: EnvironmentId) => string;
  readonly onClose: () => void;
}) {
  return (
    <Dialog
      open={target !== null}
      onOpenChange={(open) => {
        if (!open) onClose();
      }}
    >
      <DialogPopup className="max-w-md">
        {target === null ? null : (
          <AddressForm
            environmentId={environmentId}
            target={target}
            labelOf={labelOf}
            onClose={onClose}
          />
        )}
      </DialogPopup>
    </Dialog>
  );
}

function AddressForm({
  environmentId,
  target,
  labelOf,
  onClose,
}: {
  readonly environmentId: EnvironmentId;
  readonly target: AddressTarget;
  readonly labelOf: (environmentId: EnvironmentId) => string;
  readonly onClose: () => void;
}) {
  const m = useMessages();
  const inputId = useId();
  const setNodeAddress = useAtomCommand(nodeGroupEnvironment.setAddress, { reportFailure: false });
  const [address, setAddress] = useState(target.address);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const { from, to } = target;
  const save = async (next: string | null) => {
    setBusy(true);
    setError(null);
    const result = await setNodeAddress({ environmentId, input: { from, to, address: next } });
    setBusy(false);
    if (result._tag === "Success") return onClose();
    setError(
      isAtomCommandInterrupted(result)
        ? "The connection was lost before the answer came."
        : atomCommandFailureMessage(result, m),
    );
  };
  return (
    <form
      className="flex min-h-0 flex-col"
      onSubmit={(event) => {
        event.preventDefault();
        if (parsePeerSshAddress(address) === null) {
          setError("Enter an SSH address such as user@host or user@host:22.");
        } else {
          void save(address.trim());
        }
      }}
    >
      <DialogHeader>
        <DialogTitle>
          Address of <bdi>{labelOf(to)}</bdi>
        </DialogTitle>
        <DialogDescription>
          {from === null ? (
            "Where the other nodes reach it over SSH."
          ) : (
            <>
              Where <bdi>{labelOf(from)}</bdi> alone reaches it over SSH. The other nodes keep
              theirs.
            </>
          )}
        </DialogDescription>
      </DialogHeader>
      <DialogPanel>
        <div className="space-y-1.5">
          <label htmlFor={inputId} className="block text-xs font-medium text-foreground">
            SSH address
          </label>
          <Input
            id={inputId}
            font="mono"
            value={address}
            onChange={(event) => setAddress(event.target.value)}
            disabled={busy}
            spellCheck={false}
            autoCapitalize="off"
            autoFocus
          />
          {error === null ? null : (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          )}
        </div>
      </DialogPanel>
      <DialogFooter>
        {target.ownAddress ? (
          <Button type="button" variant="outline" disabled={busy} onClick={() => void save(null)}>
            Use the usual address
          </Button>
        ) : null}
        <DialogClose disabled={busy} render={<Button type="button" variant="outline" />}>
          Cancel
        </DialogClose>
        <Button type="submit" disabled={busy || address.trim() === ""}>
          {busy ? "Saving…" : "Save"}
        </Button>
      </DialogFooter>
    </form>
  );
}
