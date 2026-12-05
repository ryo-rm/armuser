// CRC32, the flag-manipulation instructions (FEAT_FlagM, FEAT_FlagM2), DIT and SB.
#include "../core_fixture.h"
#include <string>

// One instruction at kBase with the flags nzcv (N is bit 3) and x1, x2 as given; the flags after it.
static unsigned flags_after(Fx *f, uint32_t word, unsigned nzcv, uint64_t x1 = 0) {
  put(f, kBase, word);
  f->st->pstate = nzcv << 28;
  f->st->x[1] = x1;
  f->st->pc = kBase;
  run_words(f, 1);
  return f->st->pstate >> 28;
}

// crc32* w0, w1, w2 with the accumulator in w1 and the data in x2.
static uint64_t crc_of(Fx *f, uint32_t word, uint64_t acc, uint64_t data) {
  put(f, kBase, word);
  f->st->x[0] = 0xdeadbeefdeadbeef; f->st->x[1] = acc; f->st->x[2] = data;
  f->st->pc = kBase;
  run_words(f, 1);
  return f->st->x[0];
}

TEST_CASE("test_crc32_of_the_check_string_is_the_standard_value") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x9ac24c20);      // crc32x w0, w1, x2
  put(&f, kBase + 4, 0x1ac24000);  // crc32b w0, w0, w2
  f.st->x[1] = 0xffffffff; f.st->x[2] = 0x3837363534333231; f.st->pc = kBase;  // "12345678"
  run_words(&f, 1);
  f.st->x[2] = 0x39;  // "9"
  run_words(&f, 1);
  CHECK_EQ(~f.st->x[0] & 0xffffffff, 0xcbf43926);
  fx_free(&f);
}

TEST_CASE("test_crc32c_of_the_check_string_is_the_standard_value") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x9ac25c20);      // crc32cx w0, w1, x2
  put(&f, kBase + 4, 0x1ac25000);  // crc32cb w0, w0, w2
  f.st->x[1] = 0xffffffff; f.st->x[2] = 0x3837363534333231; f.st->pc = kBase;
  run_words(&f, 1);
  f.st->x[2] = 0x39;
  run_words(&f, 1);
  CHECK_EQ(~f.st->x[0] & 0xffffffff, 0xe3069283);
  fx_free(&f);
}

TEST_CASE("test_crc32_takes_the_low_bytes_of_the_data_register_of_its_size") {
  Fx f; fx_new(&f);
  const uint64_t d = 0x1122334455667788;
  CHECK_EQ(crc_of(&f, 0x1ac24020, 0x12345678, d), 0xbdafc64a);  // crc32b
  CHECK_EQ(crc_of(&f, 0x1ac24420, 0x12345678, d), 0x58d5e3d7);  // crc32h
  CHECK_EQ(crc_of(&f, 0x1ac24820, 0x12345678, d), 0xdfdcd195);  // crc32w
  CHECK_EQ(crc_of(&f, 0x9ac24c20, 0x12345678, d), 0xc26df9b6);  // crc32x
  CHECK_EQ(crc_of(&f, 0x1ac25020, 0x12345678, d), 0xf37c5b23);  // crc32cb
  CHECK_EQ(crc_of(&f, 0x1ac25420, 0x12345678, d), 0x964c3197);  // crc32ch
  CHECK_EQ(crc_of(&f, 0x1ac25820, 0x12345678, d), 0xf1642438);  // crc32cw
  CHECK_EQ(crc_of(&f, 0x9ac25c20, 0x12345678, d), 0x693b8e8b);  // crc32cx
  fx_free(&f);
}

TEST_CASE("test_crc32_uses_only_the_low_word_of_the_accumulator") {
  Fx f; fx_new(&f);
  CHECK_EQ(crc_of(&f, 0x1ac24020, 0xffffffff12345678, 0x1122334455667788), 0xbdafc64a);
  fx_free(&f);
}

TEST_CASE("test_crc32_with_the_zero_register") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0x1ac2403f);  // crc32b wzr, w1, w2: nothing is written
  f.st->x[1] = 5; f.st->x[2] = 6; f.st->pc = kBase;
  run_words(&f, 1);
  CHECK_EQ(f.st->pc, kBase + 4);
  put(&f, kBase, 0x1ac243e0);  // crc32b w0, wzr, w2: the accumulator is zero
  f.st->x[0] = 1; f.st->pc = kBase;
  run_words(&f, 1);
  CHECK_EQ(f.st->x[0], 0xe963a535);  // the CRC-32 table entry of 6
  fx_free(&f);
}

TEST_CASE("test_cfinv_inverts_the_carry_flag") {
  Fx f; fx_new(&f);
  CHECK_EQ(flags_after(&f, 0xd500401f, 0x8), 0xa);
  CHECK_EQ(flags_after(&f, 0xd500401f, 0xa), 0x8);
  fx_free(&f);
}

TEST_CASE("test_xaflag_converts_the_flags_from_the_external_format") {
  Fx f; fx_new(&f);
  CHECK_EQ(flags_after(&f, 0xd500403f, 0x9), 0x8);  // not carry, not zero
  CHECK_EQ(flags_after(&f, 0xd500403f, 0x4), 0x3);  // zero, not carry
  CHECK_EQ(flags_after(&f, 0xd500403f, 0x2), 0x2);  // carry
  CHECK_EQ(flags_after(&f, 0xd500403f, 0x6), 0x6);  // zero and carry
  fx_free(&f);
}

TEST_CASE("test_axflag_converts_the_flags_to_the_external_format") {
  Fx f; fx_new(&f);
  CHECK_EQ(flags_after(&f, 0xd500405f, 0xf), 0x4);
  CHECK_EQ(flags_after(&f, 0xd500405f, 0x2), 0x2);
  CHECK_EQ(flags_after(&f, 0xd500405f, 0x1), 0x4);
  CHECK_EQ(flags_after(&f, 0xd500405f, 0x8), 0x0);
  fx_free(&f);
}

TEST_CASE("test_rmif_rotates_the_register_and_inserts_the_masked_flags") {
  Fx f; fx_new(&f);
  CHECK_EQ(flags_after(&f, 0xba018425, 0xe, 0xa), 0xb);  // rmif x1, #3, #5: rotated low bits 0001, mask Z and V
  CHECK_EQ(flags_after(&f, 0xba00042f, 0x0, 0x5), 0x5);  // rmif x1, #0, #15
  CHECK_EQ(flags_after(&f, 0xba00042f, 0xf, 0x0), 0x0);
  fx_free(&f);
}

TEST_CASE("test_setf8_and_setf16_set_n_z_and_v_and_keep_c") {
  Fx f; fx_new(&f);
  CHECK_EQ(flags_after(&f, 0x3a00082d, 0x2, 0x180), 0xa);   // setf8 w1: bits 8 and 7 are one, so V = 0
  CHECK_EQ(flags_after(&f, 0x3a00082d, 0x2, 0x100), 0x7);   // low byte zero, bit 8 differs from bit 7
  CHECK_EQ(flags_after(&f, 0x3a00082d, 0xd, 0xabcd0000), 0x4);  // bits above 8 are ignored
  CHECK_EQ(flags_after(&f, 0x3a00482d, 0x2, 0x18000), 0xa);  // setf16 w1
  CHECK_EQ(flags_after(&f, 0x3a00482d, 0x2, 0x10000), 0x7);
  CHECK_EQ(flags_after(&f, 0x3a00482d, 0x0, 0xabcd0000), 0x5);
  fx_free(&f);
}

TEST_CASE("test_dit_is_set_by_msr_immediate_and_by_msr_register_and_read_by_mrs") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd503415f);      // msr dit, #1
  put(&f, kBase + 4, 0xd53b42a0);  // mrs x0, dit
  put(&f, kBase + 8, 0xd503405f);  // msr dit, #0
  put(&f, kBase + 12, 0xd53b42a0);
  put(&f, kBase + 16, 0xd51b42a1);  // msr dit, x1
  put(&f, kBase + 20, 0xd53b42a0);
  f.st->pstate = 0xa0000000; f.st->x[1] = ~0ULL; f.st->pc = kBase;
  run_words(&f, 2);
  CHECK_EQ(f.st->x[0], 1 << 24);
  run_words(&f, 2);
  CHECK_EQ(f.st->x[0], 0);
  run_words(&f, 2);
  CHECK_EQ(f.st->x[0], 1 << 24);
  CHECK_EQ(f.st->pstate >> 28, 0xa);
  fx_free(&f);
}

TEST_CASE("test_sb_changes_nothing") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd50330ff);  // sb
  f.st->pstate = 0x50000000; f.st->x[0] = 7; f.st->pc = kBase;
  run_words(&f, 1);
  CHECK_EQ(f.st->pc, kBase + 4);
  CHECK_EQ(f.st->pstate, 0x50000000);
  CHECK_EQ(f.st->x[0], 7);
  fx_free(&f);
}

TEST_CASE("test_msr_immediate_to_a_field_outside_user_mode_is_undefined") {
  Fx f; fx_new(&f);
  char text[96];
  put(&f, kBase, 0xd500419f);  // msr pan, #1
  f.st->pc = kBase;
  CHECK_EQ(armu_cpu_run(f.c, 1, ARMU_RUN_EXACT, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_UNDEFINED);
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "MSR (immediate) to a PSTATE field outside user mode");
  fx_free(&f);
}

TEST_CASE("test_mrs_and_msr_of_the_register_table_still_work") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd51b4200);      // msr nzcv, x0
  put(&f, kBase + 4, 0xd53b4201);  // mrs x1, nzcv
  put(&f, kBase + 8, 0xd53bd042);  // mrs x2, tpidr_el0
  f.st->x[0] = 0x90000000; f.st->tpidr_el0 = 0x1234; f.st->pc = kBase;
  run_words(&f, 3);
  CHECK_EQ(f.st->x[1], 0x90000000);
  CHECK_EQ(f.st->x[2], 0x1234);
  fx_free(&f);
}

// ARMU_RUN_TRAP_SYSREG stops msr dit, #imm before it executes, as it stops the mrs and the msr of the same register: an embedder that
// emulates the system registers through the trap sees every write of DIT. The flag instructions, which share the encoding of msr of
// a PSTATE field, are not system register accesses and run.
TEST_CASE("test_trap_sysreg_stops_msr_dit_immediate_and_runs_the_flag_instructions") {
  Fx f; fx_new(&f);
  char text[64];
  put(&f, kBase, 0xd500401f);      // cfinv
  put(&f, kBase + 4, 0xd503415f);  // msr dit, #1
  put(&f, kBase + 8, 0xd53b42a0);  // mrs x0, dit
  CHECK_EQ(armu_cpu_run(f.c, 0, ARMU_RUN_TRAP_SYSREG, &f.ev), ARMU_OK);
  CHECK_EQ(f.ev.kind, ARMU_EV_FAULT);
  CHECK_EQ(f.ev.code, ARMU_FAULT_SYSREG);
  CHECK_EQ(f.ev.insn, 0xd503415f);
  CHECK_EQ(f.st->pc, kBase + 4);
  CHECK_EQ(f.st->pstate, 0x20000000);   // cfinv ran, DIT is as it was
  armu_event_text(f.c, text, sizeof text);
  CHECK_EQ(std::string(text), "sys #3, C4, C1, #2");
  run_words(&f, 1);                     // without the flag it executes
  CHECK_EQ(f.st->pstate, 0x21000000);
  fx_free(&f);
}

TEST_CASE("test_id_registers_report_crc32_the_flag_instructions_dit_and_sb") {
  Fx f; fx_new(&f);
  put(&f, kBase, 0xd5380600);      // mrs x0, ID_AA64ISAR0_EL1
  put(&f, kBase + 4, 0xd5380621);  // mrs x1, ID_AA64ISAR1_EL1
  put(&f, kBase + 8, 0xd5380402);  // mrs x2, ID_AA64PFR0_EL1
  f.st->pc = kBase;
  run_words(&f, 3);
  CHECK_EQ((f.st->x[0] >> 16) & 15, 1);  // CRC32
  CHECK_EQ((f.st->x[0] >> 52) & 15, 2);  // TS = 2: FEAT_FlagM and FEAT_FlagM2
  CHECK_EQ((f.st->x[1] >> 36) & 15, 1);  // SB
  CHECK_EQ((f.st->x[2] >> 48) & 15, 1);  // DIT
  fx_free(&f);
}
