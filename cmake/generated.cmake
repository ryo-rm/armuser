# The inputs of the generated tables, which the job `generated` of .github/workflows/ci.yml fetches (ctest -L generated) and
# regenerates the tables from: the unistd.h of the kernel (GPL-2.0-only WITH Linux-syscall-note: tools/gen_syscalls.ts reads it, and its output holds numbers
# and names only) and Arm's machine-readable instruction description (AARCHMRS, BSD-3-Clause). A file of a googlesource repository has no raw URL:
# cmake/fetch.cmake decodes the base64 that ?format=TEXT serves. tests/e2e/inputs.cmake and tests/difftest/CMakeLists.txt read files of the same description.
armu_fetch(generated linux-unistd.h
  https://raw.githubusercontent.com/torvalds/linux/4f069ab1ec243e6b60dc438772905855c60774e8/include/uapi/asm-generic/unistd.h
  2e6a1b646c5111ad76db86c0508684223d9956384e1d23e86733eca09505d02d)
set(ARMU_AARCHMRS https://kernel.googlesource.com/pub/scm/linux/kernel/git/maz/AARCHMRS/+/1346b16d47619400448f3cb6d4f22d62d3b76848)
armu_fetch(generated aarchmrs-Instructions.json ${ARMU_AARCHMRS}/Instructions.json?format=TEXT ef75f3ec02df1b9b9c0612f4ea259d6710ac3de686b097d8f9c83d1d97aa800a)
armu_fetch(difftest_spec aarchmrs-Instructions.json)
armu_fetch(generated aarchmrs-Features.json ${ARMU_AARCHMRS}/Features.json?format=TEXT 4895f896d54b119c8f4916484f72532353a557e3a767393ac4fff382d317619e)
# The two headers of Node-API at the release that tests/e2e/inputs.cmake pins by its source archive (MIT): tools/gen_node_api.ts reads them for packages/node-api/src/node-api/node_api.S, which
# holds the names and signatures of the functions only.
set(ARMU_NODE_SOURCE https://raw.githubusercontent.com/nodejs/node/193c052e408b17c35a6c867858c16bcdfe89f5da/src)
armu_fetch(generated node-js_native_api.h ${ARMU_NODE_SOURCE}/js_native_api.h 82d3708ce120f8000ec34d72e1aa70b0d7d8a43027986293681374a71b2cb840)
armu_fetch(generated node-node_api.h ${ARMU_NODE_SOURCE}/node_api.h 2d4560831e525b47b060ec8a0864ab73993df9e20215ce9f0fe7b24cd31af32a)
set_tests_properties(fetch_linux-unistd.h fetch_aarchmrs-Instructions.json fetch_aarchmrs-Features.json fetch_node-js_native_api.h fetch_node-node_api.h PROPERTIES LABELS generated)
