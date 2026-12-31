/* armuser linux: the part of a run a C or C++ caller may read directly. Only the tests use it.
   armu_linux begins with these fields in this order (crates/linux/src/lib.rs, ArmuLinux); what follows them is private. host is the copy the run
   keeps of the table it was made with. eng, cpu and st belong to the
   initial process, cpu and st to its first thread (after an execve, to the thread that called it), and stay valid until the next step, armu_linux_free or armu_linux_set_page_source,
   which makes new engines: after it they are those of the initial process and its current thread. */
#ifndef ARMUSER_LINUX_PROCESS_H
#define ARMUSER_LINUX_PROCESS_H
#include <stdint.h>
#include "armuser/elf.h"
#include "armuser/linux.h"
#include "armuser/cpu.h"
#include "armuser/mem.h"

#ifdef __cplusplus
namespace armu::lnx {
constexpr uint64_t kGuestLo = 0x10000;  // the first guest address. Everything below it faults, address 0 included.
}
#endif

struct armu_linux {
  const armu_host *host;
  armu_engine *eng;
  armu_cpu *cpu;
  armu_cpu_state *st;
};

/* For the tests of the paths a shortage of memory takes, which no test could otherwise reach at a chosen moment: the next `unmaps` calls by which the layer
   takes the frames of a run that has a page source off the page map of the core are refused, as the core refuses them when it has no memory for the new
   layout, and the next `frames` frames are not given, as when the allocator has none. The counts belong to the calling thread and apply to every run;
   0 and 0 end it. The native libraries export it, but no public header declares it: it is no API, and any release may change it. */
#ifdef __cplusplus
extern "C" {
#endif
void armu_linux_test_refuse(uint32_t unmaps, uint32_t frames);
/* For the tests of the host threads of armu_linux_worker_run: the workers attached to the run, the slices it handed out to workers since
   armu_linux_new, the most that ran at once, the system calls it handled while a worker ran a slice, and the faults of workers on a page that
   had memory by then, after which the thread ran its instruction again. No API either. */
void armu_linux_test_board(const armu_linux *p, uint32_t *attached, uint64_t *slices, uint32_t *most, uint64_t *beside,
                          uint64_t *again);
#ifdef __cplusplus
}
#endif
#endif
