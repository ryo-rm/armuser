execute_process(COMMAND awk -F "\t" -v "shards=${SHARDS}" [=[
  BEGIN { for (i = 0; i < shards; i++) printf "" > ("corpus" i ".tsv") }
  !($2 in part) { part[$2] = forms++ % shards }
  { print > ("corpus" part[$2] ".tsv") }
]=] "${CORPUS}" COMMAND_ERROR_IS_FATAL ANY)
