# Managed policy

A managed policy lets an administrator set defaults, lock settings, and restrict capabilities (such as maximum permission mode, allowed providers, or remote access) for every user on a machine. The rs3 server enforces the policy for all connected clients (desktop and web).

## Roll out a policy

1. Author a JSON policy (see [Write a policy](#write-a-policy)). Do **not** include secrets—all local users can read the policy.
2. Validate it: `rs3 policy check policy.json`.
3. Deploy via MDM/GPO or a file to [one supported location](#where-the-policy-goes).
4. Restart rs3 on the machine (policies load at startup only).
5. Verify with `rs3 policy show`.

## Write a policy

```json
{
  "schemaVersion": 1,
  "organization": "Example Corp",
  "supportUrl": "https://it.example.com/rs3",
  "settings": {
    "defaultRuntimeMode": { "value": "approval-required", "locked": false },
    "defaultAutoPull": { "value": false, "locked": true }
  },
  "limits": {
    "maxRuntimeMode": "auto-accept-edits",
    "clients": ["desktop", "local-browser"]
  }
}
```

`schemaVersion` and `organization` are required. Locked controls display your organization name and optional `supportUrl` in Settings.

## Where the policy goes

Use **one** source per machine (having both a native policy and a policy file prevents rs3 from starting):

| OS          | Native policy                                                                   | Policy file (admin-writable only)              |
| ----------- | ------------------------------------------------------------------------------- | ---------------------------------------------- |
| **macOS**   | Device configuration profile for `local.rs3.desktop`                            | `/Library/Application Support/rs3/policy.json` |
| **Windows** | GPO template or `Policy` (`REG_SZ`) under `HKLM\SOFTWARE\Policies\Rs3Tools\rs3` | `C:\Program Files\rs3\policy.json`             |
| **Linux**   | —                                                                               | `/etc/rs3/policy.json`                         |

- **macOS profile**: Generate `macos/rs3.mobileconfig` with `rs3 policy templates <dir> --policy policy.json` (or `plutil -convert xml1 -o local.rs3.desktop.plist policy.json`). Deploy as a single device profile (profiles cannot represent `null`; use a policy file if needed).
- **Windows GPO**: Generate `windows/rs3.admx` and `windows/en-US/rs3.adml` with `rs3 policy templates <dir>`, import into `PolicyDefinitions`/Intune under **Computer Configuration → Administrative Templates → rs3**, set **Organization**, run `gpupdate /target:computer /force`, and restart rs3.
- **Windows registry**: Set `Policy` (`REG_SZ`) to single-line JSON (do not mix with GPO template values).

## Host the policy remotely

Deploy a pointer once, then change the policy by replacing one file on a web server:

1. Create a signing key: `openssl genpkey -algorithm ed25519 -out key.pem`, then `openssl pkey -in key.pem -pubout`. Keep `key.pem` private.
2. Sign the policy and publish the result at an `https` URL that needs no sign-in and does not redirect: `rs3 policy sign policy.json --key key.pem --url https://it.example.com/rs3.jwt > rs3.jwt`.
3. Deploy this pointer in any location above, except the Windows GPO template: use the registry `Policy` value or the policy file there. It cannot hold `settings` or `limits` of its own. `rs3 policy check` on the pointer confirms that the published policy works.

```json
{
  "schemaVersion": 1,
  "organization": "Example Corp",
  "remote": {
    "url": "https://it.example.com/rs3.jwt",
    "publicKeys": ["-----BEGIN PUBLIC KEY-----\n...\n-----END PUBLIC KEY-----"]
  }
}
```

rs3 downloads the policy every time it starts. If it cannot download or use it, it applies the last copy that worked. With no such copy, it **refuses to start**, so make sure each machine can reach the URL the first time.

To start without restrictions in that case instead, add `"required": false` to `remote`. Do not use this when the policy is a security control: the saved copy is in the user's home folder, so a user who deletes it and blocks the URL gets around the policy.

rs3 also accepts any earlier policy you signed for the same URL. To retire one, sign with a new key and remove the old key from the pointer.

To change the signing key, deploy both public keys in `publicKeys`, publish a policy signed with the new key, then remove the old one. Versions without remote policy support refuse to start with a pointer, so update rs3 first.

## Check what the server loaded

Run `rs3 policy show` as the user running rs3 to inspect the installed policy, fingerprint, and whether the running server has loaded it. After any policy change or removal, restart the desktop app or run `rs3 service restart`. Removing a policy restores the user's own saved settings.

> Note: rs3 **refuses to start** if a policy is unreadable, invalid, uses unknown keys from a newer version, or conflicts with another policy source. Always validate with `rs3 policy check` and upgrade rs3 before deploying newer keys.

## Settings

Run `rs3 policy settings` to list every manageable path from `settings.json` and its default.

- `"locked": false` sets a default (users can override).
- `"locked": true` enforces the value across Settings and project overrides.

Key constraints:

- Lock `worktreeCleanup` together with `storageCleanup` worktree rules.
- `observability` (OTLP endpoints) cannot be managed by policy.
- Lock `providerInstances.<id>` as a whole, or pin per-driver fields under [`limits.providers.instances`](#providers).
- A locked object also locks the fields you leave out, at their defaults. This includes fields a later version adds.

## Limits

```json
{
  "schemaVersion": 1,
  "organization": "Example Corp",
  "limits": {
    "maxRuntimeMode": "auto-accept-edits",
    "clients": ["desktop"],
    "webhookTasks": false,
    "previewTunnel": false,
    "worktreeLayoutCommands": false,
    "providers": {
      "allowedDrivers": ["opencode"],
      "instances": {
        "opencode": {
          "locked": true,
          "environment": [{ "name": "OPENCODE_CONFIG_DIR", "value": "/etc/opencode" }]
        }
      }
    }
  }
}
```

### Permission modes

`maxRuntimeMode` caps all threads (`approval-required`, `auto-accept-edits`, `auto`, or `full-access`). Threads above the cap cannot run until lowered.

When `maxRuntimeMode` is set, users cannot modify provider launch settings (`binaryPath`, config home, or env vars)—pin required values (including absolute `binaryPath`s so user `PATH` entries can't shadow them) in `providers.instances`.

### Clients

`clients` allows any subset of `desktop`, `local-browser`, and `remote` (keep `desktop` on desktop machines).

- Omitting `remote` restricts the server to loopback, revokes paired devices, disables LAN, and refuses startup if a legacy service has LAN enabled. Run `rs3 up --no-lan` to disable it.

### Other capabilities

- `webhookTasks: false`: Disables scheduled-task webhooks.
- `previewTunnel: false`: Disables remote `localhost` port forwarding.
- `linkedEnvironments: false`: Disables node groups. A machine already in one stops answering the others and can only leave it. Omitting `remote` from `clients` also keeps other machines out, because their links sign in like a paired device.
- `worktreeLayoutCommands: false`: Disables `rs3.json` `worktreeLayout` `create`/`remove` commands.

### Providers

- `providers.allowedDrivers` lists the permitted drivers. Use `["opencode"]` to allow OpenCode.
- `providers.instances` sets or locks fields across OpenCode instances. Locking `binaryPath` also prevents an external `serverUrl` from bypassing the selected executable.

## What a policy does not cover

- **Provider CLIs**: Restrict underlying CLIs with their own managed settings.
- **WSL**: Managed Windows desktop disables its WSL environment; a server started manually inside WSL reads `/etc/rs3/policy.json` in that distro.
- **Local admins / port forwarding**: Administrators can modify policies or rs3 binaries, and users can still port-forward loopback sockets with external tools. Use OS/MDM controls for binary integrity and network isolation.
