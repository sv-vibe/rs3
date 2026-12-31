#!/bin/sh
# usage: test-install.sh <Linux server archive>
# Installs the server the way the app does over SSH, with the app's own scripts, on the oldest
# system it supports. Run it as root in that system's image, which has no curl, Git, Node or OpenCode.
set -eu
archive=$(readlink -f "$1")
scripts=$(readlink -f apps/native/core/src/host/scripts)
protocol=$(sed -n 's/^export const ORCHESTRATION_PROTOCOL_VERSION = \([0-9]*\).*/\1/p' packages/contracts/src/*.ts)
export HOME=/tmp/install-test RS3_NO_BROWSER=1
mkdir "$HOME" && cd "$HOME"
! command -v curl && ! command -v node && ! command -v opencode && ! command -v git || { echo "This system is not bare." >&2; exit 1; }
name=${archive##*/rs3-}
version=${name%-linux-x64.tar.gz}
fill() {
  sed "s|0\.0\.0-rs3version|$version|g; s|http://rs3\.release\.base||g; s|0000rs3uploadsha256|$(sha256sum "$archive" | cut -d' ' -f1)|g; s|0000rs3statekey0|test|g" "$scripts/$1"
}

echo "== The server asks for the archive"
fill ssh-launch.sh >launch.sh
! sh -s -- test <launch.sh 2>asked || { echo "It started without an archive." >&2; exit 1; }
grep RS3_UPLOAD_NEEDED asked

echo "== The app sends it, and the server starts"
eval "$(fill ssh-upload.txt)" <"$archive"
sh -s -- test <launch.sh >launched
cat launched
port=$(sed -n 's/.*"remotePort":\([0-9]*\).*/\1/p' launched)
fill ssh-pair.sh | sh -s | grep -q '"credential"'
echo "It gives out a pairing code."

echo "== A client finds OpenCode, a file search and a terminal in the running server"
root=$HOME/.rs3/runtime/versions/$version
"$root/rs3" --version
bundled=$("$root/bin/opencode" --version | sed 's/^.*v//')
mkdir -p files/below && : >files/below/needle.txt
# Nothing here can speak WebSocket but the Node inside rs3, which runs a script it gets this way.
cat >client.cjs <<'END'
const { ORIGIN, TOKEN, PROTOCOL, FOLDER, OPENCODE, OPENCODE_VERSION } = process.env;
const fail = (why) => {
  console.error(`FAILED: ${why}`);
  process.exit(1);
};
let step = "connect";
setTimeout(() => fail(`no answer to: ${step}`), 60_000);
(async () => {
  const headers = { authorization: `Bearer ${TOKEN}` };
  const answer = await fetch(`${ORIGIN}/api/auth/websocket-ticket/rpc`, { method: "POST", headers });
  const { ticket } = await answer.json();
  const query = new URLSearchParams({ orchestrationProtocol: PROTOCOL, wsTicket: ticket });
  const socket = new WebSocket(`${ORIGIN.replace("http", "ws")}/ws?${query}`);
  await new Promise((resolve) => (socket.onopen = resolve));
  socket.onclose = () => fail(`the server closed the connection during: ${step}`);
  const open = new Map();
  const send = (message) => socket.send(JSON.stringify(message));
  const call = (tag, payload, onChunk) =>
    new Promise((resolve) => {
      const id = String(open.size + 1);
      open.set(id, { tag, resolve, onChunk });
      send({ _tag: "Request", id, tag, payload, headers: [] });
    });
  socket.onmessage = ({ data }) => {
    for (const message of [JSON.parse(data)].flat()) {
      const request = open.get(message.requestId);
      if (message._tag === "Ping") send({ _tag: "Pong" });
      if (message._tag === "Chunk") {
        send({ _tag: "Ack", requestId: message.requestId });
        message.values.forEach(request.onChunk);
      }
      if (message._tag === "Exit") {
        if (message.exit._tag !== "Success") fail(`${request.tag}: ${JSON.stringify(message.exit)}`);
        request.resolve(message.exit.value);
      }
    }
  };

  step = "file search";
  const { entries } = await call("projects.searchEntries", { cwd: FOLDER, query: "needle", limit: 5 });
  if (entries[0]?.path !== "below/needle.txt") fail(`file search found ${JSON.stringify(entries)}`);
  console.log("File search works.");

  step = "terminal";
  const terminal = { threadId: "install-test", terminalId: "1" };
  await new Promise((resolve) => {
    let output = "";
    call("terminal.attach", { ...terminal, cwd: FOLDER }, (event) => {
      if (event.type === "snapshot") {
        call("terminal.write", { ...terminal, data: 'echo "<$(tty) $(command -v opencode)>"\n' });
      }
      output += event.type === "output" ? event.data : "";
      const [, tty, opencode] = /<(\/dev\/pts\/\d+) (.*?)>/.exec(output) ?? [];
      if (!tty) return;
      if (opencode !== OPENCODE) fail(`a terminal finds OpenCode at "${opencode}"`);
      console.log("A terminal works, and finds the bundled OpenCode.");
      resolve();
    });
  });

  step = "OpenCode";
  for (;;) {
    const { providers } = await call("server.getConfig", {});
    const found = providers.find((provider) => provider.driver === "opencode");
    if (found?.status === "ready") {
      if (found.version !== OPENCODE_VERSION) fail(`the server uses OpenCode ${found.version}`);
      console.log(`The server uses OpenCode ${found.version}: ${found.message}`);
      process.exit(0);
    }
    step = `OpenCode, which is ${JSON.stringify({ ...found, models: undefined })}`;
    await new Promise((resolve) => setTimeout(resolve, 500));
  }
})().catch((error) => fail(error.stack));
END
ORIGIN="http://127.0.0.1:$port" TOKEN=$("$root/rs3" auth session issue --token-only) PROTOCOL=$protocol \
  FOLDER="$HOME/files" OPENCODE="$root/bin/opencode" OPENCODE_VERSION=$bundled \
  NODE_OPTIONS="--require $HOME/client.cjs" "$root/rs3" --version | tee client
grep -q "The server uses OpenCode" client

echo "== The upload is gone, and the server stops"
if ls -A "$HOME/.rs3/runtime/versions" | grep upload; then exit 1; fi
server=$(cat "$HOME/.rs3/ssh-launch/test/pid")
fill ssh-stop.sh | sh -s | tee stopped
grep -q '"stopped":true' stopped
# Like the stop script, this counts an exited server that nobody has reaped yet as stopped.
case $(sed -n 's/^State:[[:space:]]*//p' "/proc/$server/status" 2>/dev/null || true) in
  "" | [ZX]*) ;;
  *) echo "The server still runs." >&2; exit 1 ;;
esac
