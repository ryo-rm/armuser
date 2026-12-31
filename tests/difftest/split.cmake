get_filename_component(dir "${CORPUS}" DIRECTORY)
file(SHA256 "${CORPUS}" hash)
file(STRINGS "${dir}/corpus.inputs" manifest)
foreach(field "seed\t1" "selectors\t" "corpus_sha256\t${hash}")
  list(FIND manifest "${field}" index)
  if(index EQUAL -1)
    message(FATAL_ERROR "corpus.inputs does not match the full corpus. Expected ${field}")
  endif()
endforeach()
execute_process(COMMAND awk -F "\t" -v "shards=${SHARDS}" [=[
  BEGIN { for (i = 0; i < shards; i++) printf "" > ("corpus" i ".tsv") }
  !($2 in part) { part[$2] = forms++ % shards }
  { print > ("corpus" part[$2] ".tsv") }
  END { if (forms < shards) exit 1 }
]=] "${CORPUS}" COMMAND_ERROR_IS_FATAL ANY)
