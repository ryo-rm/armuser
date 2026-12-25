// Tests of the calls of the group ipc (System V and POSIX inter-process communication; crates/linux/src/calls/ipc.rs and queues_state.rs). The tests
// use the host table, assembler and process fixture of linux_fixture.h. The kernel's answers to what a program does with these calls are in
// tests/e2e/linux/ipc.c. These tests hold what the layer stops at, by name.
#include "../linux_fixture.h"
#include "memory.h"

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

TEST_CASE("shmat_in_the_direct_region_and_with_shm_remap_stops_by_name") {
  Guest at, remap;
  at.sys(NR_shmget, {0, 4096, kIpcCreat | 0600}, 19);
  sys_on(at, NR_shmat, 19, {0x1000000, 0}, 20).finish();
  stops_with(at, "unimplemented shmat at an address inside the direct region");
  remap.sys(NR_shmat, {0, 0, 040000}, 19).finish();
  stops_with(remap, "unimplemented shmat flags 040000 (SHM_REMAP)");
}

constexpr uint64_t kSegment = 2 * kPage, kFirst = kLazyHi - kSegment, kSecond = kFirst - kSegment;

// Makes a segment of two pages, its id in x19.
void segment(Guest &c) { c.sys(NR_shmget, {0, kSegment, kIpcCreat | 0600}, 19); }
void attach(Guest &c, unsigned save = 0, uint64_t flags = 0) { sys_on(c, NR_shmat, 19, {0, flags}, save); }
void stat(Guest &c, uint64_t buf) { sys_on(c, NR_shmctl, 19, {2, buf}); }
constexpr uint64_t kNattchInShmid = 88;
constexpr uint64_t kIpcRmid = 0, kShmRdonly = 010000;
constexpr int64_t kInvalid = -22;

TEST_CASE("two_attaches_of_a_segment_show_the_same_bytes_and_both_count") {
  Guest c;
  segment(c);
  attach(c, 20);
  attach(c, 21);
  poke(c, kFirst + kPage, 0x41);
  c.sys(NR_write, {1, kSecond + kPage, 1});
  stat(c, kBuf);
  c.sys(NR_shmdt, {kFirst}, 22).sys(NR_write, {1, kSecond + kPage, 1});
  stat(c, kBuf + 128);
  c.sys(NR_shmdt, {kFirst}, 23).finish();
  Proc g;
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), kFirst);
  CHECK_EQ(g.x(21), kSecond);
  CHECK_EQ(g.host.out, "AA");
  CHECK_EQ(g.get64(kBuf + kNattchInShmid), 2);
  CHECK_EQ(g.x(22), 0);
  CHECK_EQ(g.get64(kBuf + 128 + kNattchInShmid), 1);
  CHECK_EQ(g.x(23), kInvalid);
}

TEST_CASE("a_child_stores_into_a_segment_and_its_attaches_end_with_it") {
  Guest c;
  segment(c);
  attach(c);
  c.fork(22);
  attach(c);
  stat(c, kBuf + 256);
  poke(c, kSecond, 0x42);
  c.sys(NR_write, {1, kBuf + 256 + kNattchInShmid, 1}).finish().parent().sys(NR_wait4, {~0ull, 0, 0, 0});
  stat(c, kBuf);
  c.sys(NR_write, {1, kFirst, 1}).finish();
  Proc g;
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "\003B");
  CHECK_EQ(g.get64(kBuf + kNattchInShmid), 1);
}

TEST_CASE("a_removed_segment_stays_until_its_last_attach_goes") {
  Guest c;
  segment(c);
  attach(c);
  sys_on(c, NR_shmctl, 19, {kIpcRmid, 0}, 20);
  poke(c, kFirst, 0x43);
  c.sys(NR_write, {1, kFirst, 1});
  sys_on(c, NR_shmctl, 19, {2, kBuf}, 21);
  c.sys(NR_shmdt, {kFirst});
  sys_on(c, NR_shmctl, 19, {2, kBuf}, 22).finish();
  Proc g;
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.host.out, "C");
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), kInvalid);
}

TEST_CASE("a_read_only_attach_takes_no_write_permission") {
  Guest c;
  segment(c);
  attach(c, 20, kShmRdonly);
  c.sys(NR_mprotect, {kFirst, kPage, 3}, 21).finish();
  Proc g;
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), kFirst);
  CHECK_EQ(g.x(21), -13);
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

}  // namespace
