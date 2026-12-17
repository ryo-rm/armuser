#include <armuser/cpu.h>
#include <armuser/jit.h>
#include <armuser/mem.h>
#include <emscripten.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(expr) do { if (!(expr)) { fprintf(stderr, "failed: %s\n", #expr); abort(); } } while (0)

static armu_cpu *cpus[2];
static pthread_barrier_t ready;
static double start[2], finish[2];
static int locks, count, iterations, clear_fpsr;

EM_JS(void, count_steps, (), {
    const step = wasmExports['armu_jit_step'];
    if (typeof step !== 'function') throw new Error('counting requires the armu_jit_step export');
    globalThis.calls = {};
    wasmExports = { ...wasmExports, 'armu_jit_step': (...args) => {
        const k = args[2], calls = globalThis.calls;
        calls[k] = (calls[k] ?? 0) + 1;
        return step(...args);
    } };
});

static void *worker(void *p) {
    size_t id = (size_t)p;
    armu_cpu *cpu = cpus[id];
    armu_cpu_state *s = armu_cpu_state_ptr(cpu);
    s->pc = 0x10000;
    s->x[0] = 0x20000 + id * 0x2000;
    s->x[1] = locks ? 0x21000 : s->x[0] + 4096;
    s->x[2] = iterations;
    s->x[5] = 4;
    s->sp = 0x30000 - id * 4096;
    s->fpsr = clear_fpsr ? 0 : 16;
    if (count) count_steps();
    armu_event event = {0};
    pthread_barrier_wait(&ready);
    start[id] = emscripten_get_now();
    int rc = armu_cpu_run(cpu, 1000000000, 0, &event);
    finish[id] = emscripten_get_now();
    CHECK(rc == ARMU_OK && event.kind == ARMU_EV_FAULT && event.code == ARMU_FAULT_BRK);
    if (count) EM_ASM({ console.log(JSON.stringify(globalThis.calls)); });
    return NULL;
}

int main(int argc, char **argv) {
    CHECK(argc == 3 || (argc == 4 && !strcmp(argv[3], "zero")));
    clear_fpsr = argc == 4;
    const char *base = strrchr(argv[1], '/');
    const char *name = base ? base + 1 : argv[1];
    locks = !strcmp(name, "locks.bin") || !strcmp(name, "lse.bin");
    count = !strcmp(argv[2], "count");
    CHECK(count || !strcmp(argv[2], "time"));
    armu_config cfg = ARMU_CONFIG_INIT;
    armu_engine *engine = NULL;
    CHECK(armu_engine_new(&cfg, &engine) == ARMU_OK);
    unsigned char *mem = aligned_alloc(4096, 131072);
    CHECK(mem);
    memset(mem, 0, 131072);
    FILE *f = fopen(argv[1], "rb");
    CHECK(f && fread(mem, 1, 4096, f) && fgetc(f) == EOF);
    fclose(f);
    CHECK(armu_mem_map_direct(engine, 65536, 131072, mem, ARMU_PROT_R | ARMU_PROT_W | ARMU_PROT_X) == ARMU_OK);
    armu_jit_config jit = {sizeof jit, 0, 0};
    CHECK(armu_jit_enable(engine, &jit) == ARMU_OK);
    CHECK(!pthread_barrier_init(&ready, NULL, 2));
    for (int id = 0; id < 2; id++) {
        CHECK(armu_cpu_new(engine, &cpus[id]) == ARMU_OK);
        if (!locks) {
            float *data = (float *)(mem + 65536 + 8192 * id);
            for (int i = 0; i < 1024; i++) data[i] = 1.13 + (i % 19) * 0.043;
        }
    }
    for (int run = count ? 1 : 0; run < 2; run++) {
        iterations = count ? 1000 : (run ? 300000 : 10000);
        if (!strcmp(name, "rotate.bin") && !count) iterations /= 10;
        if (locks) {
            memset(mem + 0x11000, 0, 16);
            mem[0x11008] = 1;
        }
        armu_jit_counters before = {sizeof before}, after = {sizeof after};
        CHECK(armu_jit_stats(engine, &before) == ARMU_OK);
        pthread_t threads[2];
        for (size_t i = 0; i < 2; i++) CHECK(!pthread_create(threads + i, NULL, worker, (void *)i));
        for (int i = 0; i < 2; i++) CHECK(!pthread_join(threads[i], NULL));
        CHECK(armu_jit_stats(engine, &after) == ARMU_OK);
        if (locks) {
            CHECK(*(uint64_t *)(mem + 0x11000) == 2u * iterations);
            CHECK(*(unsigned *)(mem + 0x11008) == 1);
            CHECK(*(unsigned *)(mem + 0x1100c) == 1);
        }
        if (run) {
            uint64_t insns = after.insns - before.insns;
            CHECK(insns > 0);
            double end = finish[0] > finish[1] ? finish[0] : finish[1];
            double begin = start[0] < start[1] ? start[0] : start[1];
            printf("compiled %llu", (unsigned long long)insns);
            if (!count) printf(" ns/insn %.6f", (end - begin) * 1e6 / insns);
            puts("");
        }
    }
    pthread_barrier_destroy(&ready);
    for (int i = 0; i < 2; i++) armu_cpu_free(cpus[i]);
    armu_engine_free(engine);
    free(mem);
}
