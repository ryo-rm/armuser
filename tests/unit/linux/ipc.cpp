// Tests of the calls of the group ipc (System V and POSIX inter-process communication; crates/linux/src/calls/ipc.rs and queues_state.rs). The tests
// use the host table, assembler and process fixture of linux_fixture.h. The kernel's answers to what a program does with these calls are in
// tests/e2e/linux/ipc.c. These tests hold what the layer stops at, by name.
#include "../linux_fixture.h"

namespace {

// A call whose first argument is the result an earlier call kept in x(idreg): the id of an object, which a test cannot know.
Guest &sys_on(Guest &c, uint64_t nr, unsigned idreg, std::initializer_list<uint64_t> rest, unsigned save = 0) {
  c.raw({0xaa0003e0u | idreg << 16});   // mov x0, x(idreg)
  unsigned r = 1;
  for (uint64_t a : rest) c.mov(r++, a);
  c.mov(8, nr);
  c.raw({0xd4000001u});                 // svc #0
  if (save) c.raw({0xaa0003e0u | save});
  return c;
}

constexpr uint64_t kIpcCreat = 01000;

// Runs the program and checks that it stops with the message.
void stops_with(Guest &c, const char *message, uint64_t bss = 0) {
  Proc g;
  g.start(c, kMemSize, bss);
  const uint8_t undo[6] = {0, 0, 1, 0, 0, 0x10};   // sembuf { num 0, op 1, flg SEM_UNDO } for the call that reads it
  g.put(kBuf, undo, sizeof undo);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), message);
}

TEST_CASE("a_semaphore_operation_with_sem_undo_stops_by_name") {
  Guest c;
  c.sys(NR_semop, {0, kBuf, 1}, 19).finish();
  stops_with(c, "unimplemented semop flags 010000 (SEM_UNDO)");
}

TEST_CASE("a_timed_semaphore_operation_with_sem_undo_stops_by_name") {
  Guest c;
  c.sys(NR_semtimedop, {0, kBuf, 1, 0}, 19).finish();
  stops_with(c, "unimplemented semtimedop flags 010000 (SEM_UNDO)");
}

TEST_CASE("msgrcv_with_msg_copy_and_the_info_commands_stop_by_name") {
  Guest copy, info, sem_info, shm_lock;
  copy.sys(NR_msgrcv, {0, kBuf, 8, 0, 040000}, 19).finish();
  stops_with(copy, "unimplemented msgrcv flags 040000 (MSG_COPY)");
  info.sys(NR_msgctl, {0, 3, kBuf}, 19).finish();
  stops_with(info, "unimplemented msgctl cmd 3 (IPC_INFO)");
  sem_info.sys(NR_semctl, {0, 0, 19, kBuf}, 19).finish();
  stops_with(sem_info, "unimplemented semctl cmd 19 (SEM_INFO)");
  shm_lock.sys(NR_shmctl, {0, 11, 0}, 19).finish();
  stops_with(shm_lock, "unimplemented shmctl cmd 11 (SHM_LOCK)");
}

TEST_CASE("shmat_at_an_address_and_with_shm_remap_stop_by_name") {
  Guest at, remap;
  at.sys(NR_shmat, {0, 0x1000000, 0}, 19).finish();
  stops_with(at, "unimplemented shmat at an address");
  remap.sys(NR_shmat, {0, 0, 040000}, 19).finish();
  stops_with(remap, "unimplemented shmat flags 040000 (SHM_REMAP)");
}

TEST_CASE("a_segment_attached_twice_or_by_a_process_that_did_not_make_it_stops_by_name") {
  Guest twice, other, forked;
  twice.sys(NR_shmget, {0, 4096, kIpcCreat | 0600}, 19);
  sys_on(twice, NR_shmat, 19, {0, 0}, 20);
  sys_on(twice, NR_shmat, 19, {0, 0}, 21).finish();
  stops_with(twice, "unimplemented shmat of a segment that is attached already");
  // The copies of two processes would not follow each other.
  other.sys(NR_shmget, {0, 4096, kIpcCreat | 0600}, 19).fork(22);
  sys_on(other, NR_shmat, 19, {0, 0}, 20).finish();
  other.parent().sys(NR_wait4, {~0ull, 0, 0, 0}).finish();
  stops_with(other, "unimplemented shmat of a segment made by another process");
  // A fork of a process that has a segment attached would have to share it.
  forked.sys(NR_shmget, {0, 4096, kIpcCreat | 0600}, 19);
  sys_on(forked, NR_shmat, 19, {0, 0}, 20);
  forked.fork(22).finish();
  stops_with(forked, "unimplemented clone of a process with a shared mapping");
}

// The namespace belongs to the run: a run that starts later, wherever its state lands in memory, finds no object of an earlier one.
TEST_CASE("a_new_run_finds_no_object_of_an_earlier_run") {
  for (int run = 0; run < 3; run++) {
    Guest c;
    c.sys(NR_msgget, {0x5151, kIpcCreat | 02000 | 0600}, 19).finish();   // IPC_CREAT | IPC_EXCL
    Proc g;
    g.start(c);
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    CHECK_LE(0, g.x(19));
  }
}

constexpr int64_t kEnospc = 28;

// What the namespace holds in the host's memory is bounded by the memory of the guest.
TEST_CASE("semaphore_arrays_are_refused_past_the_memory_of_the_guest") {
  Guest c;
  c.sys(NR_semget, {0, 32000, 0600}, 19);
  for (int i = 0; i < 120; i++) c.sys(NR_semget, {0, 32000, 0600}, 20);   // 192000 bytes each, in a guest of 16 MiB
  c.finish();
  Proc g;
  g.start(c, 16ull << 20);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_LE(0, g.x(19));
  CHECK_EQ(g.x(20), -kEnospc);
}

TEST_CASE("queued_messages_are_refused_past_the_memory_of_the_guest") {
  Guest c;
  for (int i = 0; i < 1100; i++) {   // two messages fill a queue of 16384 bytes: 18 MiB in all
    c.sys(NR_msgget, {0, 0600}, 19);
    sys_on(c, NR_msgsnd, 19, {kBuf, 8192, 0}, 21);
    sys_on(c, NR_msgsnd, 19, {kBuf, 8192, 0}, 20);
  }
  c.finish();
  Proc g;
  g.start(c, 16ull << 20);
  const uint64_t type = 1;
  g.put(kBuf, &type, 8);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), -kEnomem);
}

TEST_CASE("a_process_that_exits_with_a_segment_attached_detaches_it") {
  Guest c;
  c.fork(22);
  c.sys(NR_shmget, {0x77, 4096, kIpcCreat | 0600}, 19);
  sys_on(c, NR_shmat, 19, {0, 0}, 20).finish();
  c.parent().sys(NR_wait4, {~0ull, 0, 0, 0});
  c.sys(NR_shmget, {0x77, 0, 0}, 19);
  sys_on(c, NR_shmctl, 19, {2, kBuf}, 21).finish();   // IPC_STAT
  Proc g;
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_LE(0, g.x(19));
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.get64(kBuf + 88), 0);   // shm_nattch
}

TEST_CASE("a_fork_of_a_process_with_a_read_only_segment_stops_by_name") {
  Guest c;
  c.sys(NR_shmget, {0, 4096, kIpcCreat | 0600}, 19);
  sys_on(c, NR_shmat, 19, {0, 010000}, 20);   // SHM_RDONLY
  c.fork(22).finish();
  stops_with(c, "unimplemented clone of a process with a shared mapping");
}

}  // namespace
