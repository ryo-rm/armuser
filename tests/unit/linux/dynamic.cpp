// Tests of programs with an interpreter and of file-backed memory. The tests use the host table, assembler and process fixture of linux_fixture.h.
#include "../linux_fixture.h"
#include "dynamic.h"
#include "memory.h"
#include "threads.h"

namespace {

constexpr uint64_t kAtBase = 7, kAtEntry = 9, kAtPhdr = 3, kAtPhent = 4, kAtPhnum = 5;
constexpr int64_t kEnodev = 19;

TEST_CASE("test_a_program_with_an_interpreter_starts_in_the_interpreter_with_the_vector_of_the_program") {
  Proc g;
  Guest ic;
  ic.sys(NR_brk, {0}, 19).sys(NR_mmap, {0, 0x1000, 3, kMapPrivate | kMapAnonymous, ~0ull, 0}, 20);
  ic.raw({0xd2800020u, 0xf94007e1u, 0xd2800042u}).sys(NR_write, {}, 21).finish();
  g.host.add("/lib", true);
  g.host.add("/lib/x", true);   // a name before ".." is looked up, as in a kernel
  add_program(g, "/lib/ld.so", dyn_elf(ic.code, nullptr));
  Guest mc;
  mc.sys(NR_exit_group, {7});
  uint64_t entry = 0;
  const std::vector<uint8_t> file = dyn_elf(mc.code, "/lib/./x/../ld.so", &entry);
  REQUIRE_EQ(g.exec_file(file), ARMU_OK);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.status, 0);                       // the interpreter ran, not the program (which exits with 7)
  CHECK_EQ(std::string(g.host.out.c_str()), "gu");
  const uint64_t base = auxv(g, kAtBase);
  CHECK_EQ(base % 0x10000, 0);
  CHECK_EQ(base + 0x1000 <= kStackLo && base + 0x20000 > kStackLo, true);   // the top of the free space below the stack
  const uint64_t program = auxv(g, kAtEntry) - entry;
  CHECK_EQ(program % 0x10000, 0);
  CHECK_EQ(program >= kMemSize / 16 && program + 0x1000 <= (32ull << 20) && program < base, true);
  CHECK_EQ(auxv(g, kAtPhdr), program + 64);
  CHECK_EQ(auxv(g, kAtPhent), 56);
  CHECK_EQ(auxv(g, kAtPhnum), 2);
  CHECK_EQ(g.x(19), program + 0x1000);       // the heap starts after the program
  CHECK_EQ(g.x(20), base - 0x1000);            // a mapping goes below the interpreter
}

#ifndef __EMSCRIPTEN__
TEST_CASE("test_low_hints_below_a_position_independent_program") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {32ull << 20, 256ull << 20, 3, 0x22, ~0ull, 0}, 19)
      .sys(NR_memfd_create, {511ull << 20, 0}, 20)
      .sys(NR_mmap, {544ull << 20, 4096, 1, 1, 3, 0}, 21)
      .sys(NR_mmap, {0x6fe70000, 0x7639c000 - 0x6fe70000, 3, 0x32, ~0ull, 0}, 22)
      .finish();
  REQUIRE_EQ(g.exec_file(dyn_elf(c.code, nullptr), 512ull << 20), ARMU_OK);
  g.put_str(511ull << 20, "pages");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 32ull << 20);
  CHECK_EQ(g.x(20), 3);
  CHECK_EQ(g.x(21), 544ull << 20);
  CHECK_EQ(g.x(22), 0x6fe70000);
}
#endif

TEST_CASE("test_a_static_program_has_no_interpreter_base") {
  Proc g;
  Guest c;
  c.finish();
  g.start(c);
  CHECK_EQ(auxv(g, kAtBase), 0);
  CHECK_EQ(auxv(g, kAtEntry), 0x400078);
}

TEST_CASE("test_exec_of_a_program_whose_interpreter_cannot_be_read_fails_with_a_message") {
  Proc g;
  Guest c;
  c.finish();
  CHECK_EQ(g.exec_file(dyn_elf(c.code, "/lib/missing.so")), ARMU_ERR_HOST);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "the interpreter /lib/missing.so cannot be used: errno 2");
}

TEST_CASE("test_execve_of_a_program_with_an_unusable_interpreter_fails_and_the_caller_goes_on") {
  Proc g;
  Guest c;
  const std::vector<uint32_t> empty = {0xd4000001u};
  add_program(g, "/missing", dyn_elf(empty, "/lib/missing.so"));
  add_program(g, "/directory", dyn_elf(empty, "/lib"));
  add_program(g, "/plain", dyn_elf(empty, "/lib/plain.so"));
  add_program(g, "/lib/ld.so", dyn_elf(tracer().code, nullptr));
  g.host.add("/lib", true);
  g.host.add("/lib/plain.so", false, "x");   // not executable
  add_program(g, "/ok", dyn_elf(empty, "/lib/ld.so"));
  // The registers and the memory go with the old program, so each result is stored and then written out.
  for (unsigned i = 0; i < 3; i++) {
    c.sys(NR_execve, {kPath + 0x20 * i, 0, 0}, 19);
    store(c, 19, kBuf + 8 * i);
  }
  c.sys(NR_write, {1, kBuf, 24})
      .sys(NR_execve, {kPath + 0x80, kIov, 0}, 23)    // the old program is replaced: the interpreter writes and exits
      .finish();
  g.start(c);
  g.put_str(kPath, "/missing");
  g.put_str(kPath + 0x20, "/directory");
  g.put_str(kPath + 0x40, "/plain");
  g.put_str(kPath + 0x80, "/ok");
  g.put_str(kPath + 0xa0, "hi");
  const uint64_t argv[] = {kPath + 0xa0, 0};
  g.put(kIov, argv, 16);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  int64_t results[3] = {};
  CHECK_EQ(g.host.out.size(), 26);
  memcpy(results, g.host.out.data(), std::min<size_t>(24, g.host.out.size()));
  CHECK_EQ(std::string(g.host.out.c_str() + std::min<size_t>(24, g.host.out.size())), "hi");
  CHECK_EQ(results[0], -kEnoent);
  CHECK_EQ(results[1], -kEacces);
  CHECK_EQ(results[2], -kEacces);
}

// The arm64 kernel rejects an offset that is not a page before it looks up the descriptor, and looks the descriptor up before it checks the length.
TEST_CASE("test_mmap_checks_the_offset_then_the_descriptor_then_the_length") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 99, 1}, 19)
      .sys(NR_mmap, {0, 0, kProtRead, kMapPrivate, 99, 0}, 20)
      .sys(NR_mmap, {0, 0, kProtRead, kMapPrivate | kMapAnonymous, ~0ull, 0}, 21)
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(20), -kEbadf);
  CHECK_EQ(g.x(21), -kEinval);
}

// A kernel opens a relative interpreter path against the working directory, and the layer does not resolve it: it stops, before the old program goes.
TEST_CASE("test_execve_of_an_interpreter_path_that_is_not_absolute_stops_by_name") {
  Proc g;
  Guest c;
  const std::vector<uint32_t> empty = {0xd4000001u};
  add_program(g, "/relative", dyn_elf(empty, "lib/ld.so"));
  c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/relative");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented execve of an interpreter path that is not absolute");
}

// An interpreter at fixed addresses could overlap the stack; the layer places only an ET_DYN interpreter.
TEST_CASE("test_execve_of_an_interpreter_that_is_not_et_dyn_stops_by_name") {
  Proc g;
  Guest c;
  const std::vector<uint32_t> empty = {0xd4000001u};
  std::vector<uint8_t> ld = dyn_elf(empty, nullptr);
  ld[16] = 2;   // ET_EXEC
  add_program(g, "/lib/ld.so", ld);
  add_program(g, "/prog", dyn_elf(empty, "/lib/ld.so"));
  c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
  g.start(c);
  g.put_str(kPath, "/prog");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented execve of an interpreter that is not ET_DYN");
}

TEST_CASE("test_a_file_is_mapped_from_an_offset_with_zeros_past_its_end_and_its_position_is_kept") {
  Proc g;
  std::string data(6000, 'a');
  for (size_t i = 0; i < data.size(); i++) data[i] = (char) (i * 7 % 251 + 1);
  g.host.add("/f", false, data);
  g.host.add("/dir", true);
  g.host.add("/w", false, "w");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_read, {3, kBuf, 4}, 20)
      .sys(NR_mmap, {0, 0x2000, kProtRead, kMapPrivate, 3, 0}, 21)
      .sys(NR_lseek, {3, 0, 1}, 22)                                  // the position stays after the 4 bytes read
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 0x1000}, 23)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 1}, 24)   // not a page
      .sys(NR_mmap, {0, 0, kProtRead, kMapPrivate, 3, 0}, 25)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 99, 0}, 26)
      .sys(NR_close, {3}, 0)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), kStackLo - 0x2000);
  CHECK_EQ(g.x(22), 4);
  CHECK_EQ(g.x(23), kStackLo - 0x3000);
  CHECK_EQ(g.x(24), -kEinval);
  CHECK_EQ(g.x(25), -kEinval);
  CHECK_EQ(g.x(26), -9);
  const std::vector<uint8_t> first = g.get(kStackLo - 0x2000, 0x2000), second = g.get(kStackLo - 0x3000, 0x1000);
  CHECK_EQ(memcmp(first.data(), data.data(), 6000), 0);
  CHECK_EQ(std::all_of(first.begin() + 6000, first.end(), [](uint8_t b) { return b == 0; }), true);
  CHECK_EQ(memcmp(second.data(), data.data() + 0x1000, 6000 - 0x1000), 0);
  CHECK_EQ(std::all_of(second.begin() + (6000 - 0x1000), second.end(), [](uint8_t b) { return b == 0; }), true);
}

TEST_CASE("test_mmap_of_a_file_checks_the_descriptor_and_takes_a_growing_mapping") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.add("/dir", true);
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)                       // fd 3, read only
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, kODirectory, 0}, 20)   // fd 4, a directory
      .sys(NR_openat, {kAtFdcwd, kPath, kOWronly, 0}, 21)             // fd 5, write only
      .sys(NR_pipe2, {kBuf, 0}, 0)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 4, 0}, 22)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 5, 0}, 23)
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 6, 0}, 24)    // fd 6, the read end of the pipe
      .sys(NR_mmap, {0, 0x2000, 3, kMapPrivate, 3, 1ull << 63}, 25)  // an offset no file has
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate | kMapAnonymous, 5, 0}, 26)   // an anonymous mapping takes no descriptor
      .sys(NR_mmap, {0, 0x1000, kProtRead, 1, 3, 0}, 27)              // MAP_SHARED of a file for reading
      .sys(NR_mmap, {0, 0x1000, kProtRead, 0x102, 3, 0}, 28)          // MAP_GROWSDOWN
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x20, "/dir");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(28) > 0, true);
  CHECK_EQ(g.x(27) > 0, true);
  CHECK_EQ(g.x(22), -kEnodev);
  CHECK_EQ(g.x(23), -kEacces);
  CHECK_EQ(g.x(24), -kEnodev);
  CHECK_EQ(g.x(25), -75);   // EOVERFLOW
  CHECK_EQ(g.x(26), kStackLo - 0x1000);
}

// After a restore the number the host gave a file belongs to the old host: mmap opens the file again, as read does, and does not read through the
// number, which here names the other file.
TEST_CASE("test_mmap_of_a_file_opened_before_a_restore_reads_that_file") {
  Proc g;
  g.host.add("/a", false, "aaaa");
  g.host.add("/b", false, "bbbb");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19).sys(NR_openat, {kAtFdcwd, kPath + 0x20, 0, 0}, 20);
  const uint64_t spin = c.here();
  c.spin()
      .sys(NR_read, {4, kBuf, 4}, 21)                                  // /b opens again, and takes the number /a had
      .sys(NR_mmap, {0, 0x1000, kProtRead, kMapPrivate, 3, 0}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/a");
  g.put_str(kPath + 0x20, "/b");
  stop_at_spin(g);
  forget_handles(g);
  CHECK_EQ(armu_linux_after_restore(g.p), ARMU_OK);
  leave_spin(g, spin);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(21), 4);
  CHECK_EQ(memcmp(g.get((uint64_t) g.x(22), 4).data(), "aaaa", 4), 0);
}

TEST_CASE("test_a_fixed_shared_file_mapping_in_the_direct_region_tracks_the_file") {
  Proc g;
  g.host.add("/f", false, "file");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_mmap, {0x1000000, 0x1000, 3, 0x11, 3, 0}, 20)
      .sys(NR_mmap, {0x1100000, 0x1000, 1, 1, 3, 0}, 21);
  poke(c, 0x1000000, '/');
  c.sys(NR_write, {1, 0x1100000, 4}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(20), 0x1000000);
  CHECK_EQ(g.x(21), 0x1100000);
  CHECK_EQ(g.host.out, "/ile");
}

// Without a stable file identity a shared mapping is a copy.
TEST_CASE("test_mprotect_to_writing_a_shared_mapping_of_a_file_stops_by_name") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.files["/f"].file_identity = 0;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_mmap, {0x1000000, 0x1000, kProtRead, 0x11, 3, 0}, 20)              // MAP_SHARED, PROT_READ
      .sys(NR_mprotect, {0x1000000, 0x1000, 3}, 21)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.x(20), 0x1000000);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mprotect PROT_WRITE over a shared mapping of a file");
}

TEST_CASE("test_a_write_to_a_file_that_a_shared_mapping_holds_stops_by_name_until_it_is_unmapped") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.files["/f"].file_identity = 0;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_mmap, {0x1000000, 0x1000, kProtRead, 0x11, 3, 0}, 20)
      .sys(NR_munmap, {0x1000000, 0x1000}, 21)
      .sys(NR_write, {3, kBuf, 1}, 22)                                // nothing maps the file now
      .sys(NR_mmap, {0x1000000, 0x1000, kProtRead, 0x11, 3, 0}, 23)
      .sys(NR_write, {3, kBuf, 1}, 24)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented write a write to a file that a shared mapping holds");
}

// The mapping holds the file, not its name: a write through a descriptor of it stops after the name is gone too.
TEST_CASE("test_a_write_to_a_mapped_file_whose_name_was_removed_stops_by_name") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.files["/f"].file_identity = 0;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_mmap, {0x1000000, 0x1000, kProtRead, 0x11, 3, 0}, 20)
      .sys(NR_unlinkat, {kAtFdcwd, kPath, 0}, 21)
      .sys(NR_write, {3, kBuf, 1}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented write a write to a file that a shared mapping holds");
}

TEST_CASE("test_a_write_to_a_mapped_file_that_a_rename_replaced_stops_by_name") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.files["/f"].file_identity = 0;
  g.host.add("/other", false, "other");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_mmap, {0x1000000, 0x1000, kProtRead, 0x11, 3, 0}, 20)
      .sys(NR_renameat, {kAtFdcwd, kPath + 0x20, kAtFdcwd, kPath}, 21)
      .sys(NR_write, {3, kBuf, 1}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x20, "/other");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented write a write to a file that a shared mapping holds");
}

// A host may give the inode number of a removed file to a new one, with another file_identity: that one is not the mapped file.
TEST_CASE("test_a_write_to_another_file_with_the_inode_number_of_a_mapped_one_goes_through") {
  Proc g;
  g.host.add("/f", false, "file");
  g.host.add("/g", false, "other");
  g.host.files["/f"].file_identity = 5;
  g.host.files["/g"].file_identity = 6;
  g.host.files["/g"].ino = g.host.files["/f"].ino;
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 2, 0}, 19)
      .sys(NR_mmap, {0, 0x1000, kProtRead, 1, 3, 0}, 20)
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, 2, 0}, 21)
      .sys(NR_write, {4, kBuf, 1}, 22)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.put_str(kPath + 0x20, "/g");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(22), 1);
}

TEST_CASE("test_a_truncating_open_of_a_mapped_file_through_a_link_stops_by_name") {
  Proc g;
  g.host.add("/d", true);
  g.host.add("/d/f", false, "file");
  g.host.files["/d/f"].file_identity = 0;
  g.host.files["/via"] = Node{false, "d", g.host.inos++, true};
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 19)
      .sys(NR_mmap, {0x1000000, 0x1000, kProtRead, 0x11, 3, 0}, 20)
      .sys(NR_openat, {kAtFdcwd, kPath + 0x20, 01001, 0}, 21)          // O_WRONLY | O_TRUNC
      .finish();
  g.start(c);
  g.put_str(kPath, "/d/f");
  g.put_str(kPath + 0x20, "/via/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented openat O_TRUNC of a file that a shared mapping holds");
}

// A kernel fills the pages of the program and of its interpreter from their files after MADV_DONTNEED: zeros would be wrong, so the run stops.
TEST_CASE("test_madvise_dontneed_over_the_program_stops_by_name_and_accepts_shared_memory") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 0x1000, 3, 0x21, ~0ull, 0}, 19)                // MAP_SHARED | MAP_ANONYMOUS
      .sys(NR_madvise, {(1ull << 47) - 0x1000, 0x1000, 4}, 20)        // MADV_DONTNEED
      .sys(NR_madvise, {0x400000, 0x1000, 4}, 21)                    // the image
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented madvise MADV_DONTNEED of a mapping of a file, of the program or of its interpreter");
}

TEST_CASE("test_mprotect_changes_nothing_and_checks_the_range_is_aligned_and_mapped") {
  Proc g;
  Guest c;
  c.sys(NR_mmap, {0, 0x3000, 3, kMapPrivate | kMapAnonymous, ~0ull, 0}, 19)
      .sys(NR_mprotect, {kStackLo - 0x3000, 0x3000, kProtRead}, 20)
      .sys(NR_mprotect, {kStackLo - 0x3000 + 1, 0x1000, kProtRead}, 21)
      .sys(NR_munmap, {kStackLo - 0x2000, 0x1000}, 0)
      .sys(NR_mprotect, {kStackLo - 0x3000, 0x3000, 3}, 22)           // across the hole
      .sys(NR_mprotect, {kStackLo - 0x3000, 0, 3}, 23)
      .sys(NR_mprotect, {kStackLo - 0x3000, ~0ull - 0x800, 3}, 24)    // a length that wraps when rounded up
      .sys(NR_mprotect, {0x400000, 0x1000, 5}, 25)                    // the image
      .sys(NR_mprotect, {kBrk0, 0x1000, 3}, 26)                       // past the image, where nothing is mapped
      .sys(NR_mprotect, {0x400000, 0x1000, 0x1000000}, 27)            // PROT_GROWSDOWN of a mapping that does not grow down
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.x(20), 0);
  CHECK_EQ(g.x(21), -kEinval);
  CHECK_EQ(g.x(22), -kEnomem);
  CHECK_EQ(g.x(23), 0);
  CHECK_EQ(g.x(24), -kEnomem);
  CHECK_EQ(g.x(25), 0);
  CHECK_EQ(g.x(26), -kEnomem);
}

TEST_CASE("test_prctl_sched_getaffinity_and_fadvise64_answer_as_a_kernel_with_one_cpu_does") {
  Proc g;
  g.host.add("/f", false, "file");
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, 0, 0}, 0)
      .sys(NR_prctl, {39, 0, 0, 0, 0}, 19)                 // PR_GET_NO_NEW_PRIVS
      .sys(NR_prctl, {38, 0, 0, 0, 0}, 20)                 // it cannot be cleared
      .sys(NR_prctl, {38, 1, 0, 0, 0}, 21)
      .sys(NR_prctl, {39, 0, 0, 0, 0}, 22)
      .sys(NR_sched_getaffinity, {0, 128, kBuf + 48}, 26)
      .sys(NR_sched_getaffinity, {0, 4, kBuf + 64}, 27)
      .sys(NR_fadvise64, {3, 0, 0, 4}, 28)
      .sys(NR_fadvise64, {3, 0, 0, 9}, 17)
      .sys(NR_fadvise64, {99, 0, 0, 4}, 16)
      .finish();
  g.start(c);
  g.put_str(kPath, "/f");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), 0);
  CHECK_EQ(g.x(20), -kEinval);
  CHECK_EQ(g.x(21), 0);
  CHECK_EQ(g.x(22), 1);
  CHECK_EQ(g.x(26), 8);
  CHECK_EQ(g.get64(kBuf + 48), 1);
  CHECK_EQ(g.x(27), -kEinval);
  CHECK_EQ(g.x(28), 0);
  CHECK_EQ(g.x(17), -kEinval);
  CHECK_EQ(g.x(16), -9);
}

TEST_CASE("test_prctl_options_the_layer_does_not_have_are_einval") {
  Proc g;
  Guest c;
  c.sys(NR_prctl, {22, 2, 0, 0, 0}, 19)     // PR_SET_SECCOMP
      .sys(NR_prctl, {65, 1, 0, 0, 0}, 21)  // PR_SET_MDWE
      .finish();
  g.start(c);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(19), -kEinval);
  CHECK_EQ(g.x(21), -kEinval);
}

// execve asks the file for the execute bit of the class of the caller (the owner's, the group's, the others'), by the file-system ids; for root any one of
// them will do, and none is a refusal. A file that is run is replaced by a program that exits with 42. tests/e2e/linux/identity.c holds the kernel's answers.
TEST_CASE("test_execve_asks_the_file_for_the_execute_bit_of_the_class_of_the_caller") {
  Guest done;
  done.sys(NR_exit_group, {42});
  const std::vector<uint8_t> program = elf_of(done.code);
  const struct { const char *what; int32_t perm; uint32_t owner, group; bool user, runs; } cases[] = {
      {"a user, the owner's bit of a file of root", 0700, 0, 0, true, false},
      {"a user, the bit of the others", 0711, 0, 0, true, true},
      {"a user, the bit of the group", 0010, 0, 1000, true, true},
      {"a user, the bit of the owner", 0100, 1000, 0, true, true},
      {"a user, no bit at all", 0644, 0, 0, true, false},
      {"root, the bit of the others only", 0001, 5, 5, false, true},
      {"root, no bit at all", 0666, 5, 5, false, false},
  };
  for (const auto &k : cases) {
    Proc g;
    g.host.add("/p", false, std::string(program.begin(), program.end()));
    g.host.files["/p"].perm = k.perm;
    g.host.files["/p"].uid = k.owner;
    g.host.files["/p"].gid = k.group;
    Guest c;
    if (k.user) c.sys(NR_setgid, {1000}).sys(NR_setuid, {1000});
    c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
    g.start(c);
    g.put_str(kPath, "/p");
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_EXIT);
    if (k.runs) {
      CHECK_EQ(g.status, 42);
    } else {
      CHECK_EQ(g.status, 0);
      CHECK_EQ(g.x(19), -kEacces);
    }
    (void) k.what;   // says which case a failure is
  }
}

// A file whose set-user-id or set-group-id bit would give the program other ids than the caller has stops by name, where the ids it has are the file's
// (here they would be kept, and the program would fail as if the bit were not set). A caller that already has them runs it.
TEST_CASE("test_execve_of_a_set_user_id_file_that_gives_other_ids_stops_by_name") {
  Guest done;
  done.sys(NR_exit_group, {42});
  const std::vector<uint8_t> program = elf_of(done.code);
  for (int32_t perm : {04755, 02755}) {
    for (int user = 0; user < 2; user++) {
      Proc g;
      g.host.add("/p", false, std::string(program.begin(), program.end()));
      g.host.files["/p"].perm = perm;   // owned by root, group 0
      Guest c;
      if (user) c.sys(NR_setgid, {1000}).sys(NR_setuid, {1000});
      c.sys(NR_execve, {kPath, 0, 0}, 19).finish();
      g.start(c);
      g.put_str(kPath, "/p");
      g.run();
      if (user) {
        CHECK_EQ(g.result, ARMU_LINUX_STOP);
        CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented execve of a set-user-id or set-group-id file that gives other ids than the process has");
      } else {
        CHECK_EQ(g.result, ARMU_LINUX_EXIT);   // root has the ids the file gives
        CHECK_EQ(g.status, 42);
      }
    }
  }
}

// The ids come from the file that runs: the set-id bits of a script are ignored, and those of its interpreter count.
TEST_CASE("test_execve_takes_the_set_id_bits_from_the_interpreter_of_a_script_not_from_the_script") {
  Guest done;
  done.sys(NR_exit_group, {42});
  const std::vector<uint8_t> program = elf_of(done.code);
  for (int32_t script_perm : {04755, 0755}) {
    for (int32_t interp_perm : {0755, 04755}) {
      Proc g;
      g.host.add("/p", false, std::string(program.begin(), program.end()));
      g.host.files["/p"].perm = interp_perm;
      g.host.add("/s", false, "#!/p\n");
      g.host.files["/s"].perm = script_perm;
      Guest c;
      c.sys(NR_setgid, {1000}).sys(NR_setuid, {1000}).sys(NR_execve, {kPath, 0, 0}, 19).finish();
      g.start(c);
      g.put_str(kPath, "/s");
      g.run();
      if (interp_perm == 04755) {
        CHECK_EQ(g.result, ARMU_LINUX_STOP);
      } else {
        CHECK_EQ(g.result, ARMU_LINUX_EXIT);
        CHECK_EQ(g.status, 42);
      }
    }
  }
}

}  // namespace
