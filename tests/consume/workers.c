#include <armuser/cpu.h>
#include <armuser/jit.h>
#include <armuser/mem.h>
#include <emscripten/emscripten.h>
#include <stdlib.h>

static unsigned allocations, releases;

void *armu_code_calloc(size_t n, size_t size) {
  allocations++;
  return calloc(n, size);
}

void armu_code_free(void *p) {
  if (p) releases++;
  free(p);
}

int main(void) {
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *engine;
  armu_cpu *cpu;
  armu_event event;
  const armu_jit_config jit = { .size = sizeof(armu_jit_config) };
  static uint32_t page[1024] = { 0xd4000001 };  // svc #0
  if (armu_engine_new(&cfg, &engine) != ARMU_OK ||
      armu_mem_map(engine, 0x1000, sizeof page, ARMU_PROT_R | ARMU_PROT_X, page) != ARMU_OK ||
      armu_jit_enable(engine, &jit) != ARMU_OK || armu_cpu_new(engine, &cpu) != ARMU_OK) return 1;
  armu_cpu_state_ptr(cpu)->pc = 0x1000;
  if (armu_cpu_run(cpu, 0, 0, &event) != ARMU_OK || event.kind != ARMU_EV_SYSCALL) return 2;
  armu_cpu_free(cpu);
  armu_engine_free(engine);
  if (EM_ASM_INT({ return Module["workerCount"]; }) != EXPECTED_WORKERS) return 3;
  return allocations && allocations == releases ? 0 : 4;
}
