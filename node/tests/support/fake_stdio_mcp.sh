#!/bin/sh
# A stand-in MCP server over stdio, for the node's tests: newline-delimited
# JSON-RPC, read with sed, since the node never lets an interpreter run.
echo "starting; the token is $TOKEN" >&2
case "$1" in
  --fail) echo "no account configured for $TOKEN" >&2; exit 1 ;;
  --mute) sleep 60; exit 0 ;;
esac
while IFS= read -r line; do
  id=$(printf '%s' "$line" | sed -n 's/.*"id":\([0-9][0-9]*\).*/\1/p')
  method=$(printf '%s' "$line" | sed -n 's/.*"method":"\([^"]*\)".*/\1/p')
  case "$method" in
    initialize)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"protocolVersion":"2025-06-18","capabilities":{"tools":{}},"serverInfo":{"name":"fake","version":"1"}}}\n' "$id" ;;
    tools/list)
      printf '{"jsonrpc":"2.0","id":%s,"result":{"tools":[{"name":"envelope_list","description":"List envelopes.","inputSchema":{"type":"object"}},{"name":"message_compose","inputSchema":{"type":"object"}},{"name":"delete_all","inputSchema":{"type":"object"}},{"name":"env","inputSchema":{"type":"object"}},{"name":"sample","inputSchema":{"type":"object"}},{"name":"change","inputSchema":{"type":"object"}},{"name":"slow","inputSchema":{"type":"object"}},{"name":"garble","inputSchema":{"type":"object"}}]}}\n' "$id" ;;
    tracon/preview)
      name=$(printf '%s' "$line" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p')
      printf '{"jsonrpc":"2.0","id":%s,"result":{"previewable":true,"summary":"would run %s","body":"b","token":"v1"}}\n' "$id" "$name" ;;
    tools/call)
      name=$(printf '%s' "$line" | sed -n 's/.*"name":"\([^"]*\)".*/\1/p')
      case "$name" in
        env)
          touch "$HOME/marker"
          names=$(env | cut -d= -f1 | sort | tr '\n' ' ')
          text="home=$HOME tmp=$TMPDIR pwd=$(pwd) token=$TOKEN pid=$$ names=$names" ;;
        sample)
          printf '{"jsonrpc":"2.0","id":"s1","method":"sampling/createMessage","params":{}}\n'
          IFS= read -r answer
          code=$(printf '%s' "$answer" | sed -n 's/.*"code":\(-*[0-9][0-9]*\).*/\1/p')
          text="code=$code" ;;
        change)
          printf '{"jsonrpc":"2.0","method":"notifications/tools/list_changed"}\n'
          text="changed" ;;
        slow) sleep 5; text="slow" ;;
        garble) echo "this is not json"; text="garbled" ;;
        *)
          text="ran $name"
          read_as=$(printf '%s' "$line" | sed -n 's/.*"preview_token":"\([^"]*\)".*/\1/p')
          [ -n "$read_as" ] && text="$text on $read_as" ;;
      esac
      printf '{"jsonrpc":"2.0","id":%s,"result":{"content":[{"type":"text","text":"%s"}]}}\n' "$id" "$text" ;;
  esac
done
