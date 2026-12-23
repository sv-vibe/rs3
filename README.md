# rs3

rs3 is a trimmed-down control plane for the [OpenCode](https://opencode.ai) agent, meant for private networks with self-hosted GitLab 18 or newer.

**rs3 is unofficial.** It is a fork of the [T3 Code](https://github.com/pingdotgg/t3code) source code and is not affiliated with, endorsed by, or maintained by T3 Tools, Inc.

## Run alongside T3 Code

rs3 keeps its own data in `~/.rs3`, uses the `rs3` command and reads `rs3.json` in projects. It starts with a fresh profile. Pair your devices again and add your projects in rs3. The server defaults to port 4773. Use `RS3_HOME` and `RS3_PORT` to override these defaults.

## Run from source

Install [Vite+](https://viteplus.dev/guide/), then:

```sh
vp i
vp run dev
```

Open the pairing URL that the dev runner prints. The [development runbook](./docs/operations/00_development.md) covers prerequisites, checks and desktop builds. [All docs](./docs/README.md) has the rest.

## License

The source code is under the [MIT License](./LICENSE), which does not cover T3 Tools' names or logos. See [TRADEMARK.md](./TRADEMARK.md).
