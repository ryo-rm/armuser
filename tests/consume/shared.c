#include <armuser/cpu.h>
#include <armuser/jit.h>

int main(void) {
  armu_config cfg = ARMU_CONFIG_INIT;
  armu_engine *engine;
  if (armu_engine_new(&cfg, &engine) != 0) return 1;
  int result = 0;
#ifdef ARMU_HAS_JIT
  result = armu_jit_engine_serial(engine) == 0;
#endif
  armu_engine_free(engine);
  return result;
}
