// Tests of the mapping of a device of the host (include/armuser/linux.h, "Devices of the host"): MAP_SHARED of a character device the host opened by path asks
// armu_host.mappable, the pages are the process's own, and armu_linux_device_mappings lists them for the embedder.
#include "page_source.h"

namespace {

constexpr uint64_t kFb = 0x1d00, kZero = 0x105;   // the device numbers of /dev/fb0 (major 29) and /dev/zero (major 1)
constexpr uint64_t kProtRw = 3, kProtR = 1, kMapShared = 1, kMapPrivate = 2;
constexpr int64_t kEnodev = 19, kPid = 100;
constexpr uint64_t kOrdwr = 2, kOrdonly = 0;
constexpr uint32_t kMovX0X20 = 0xaa1403e0u;   // mov x0, x20
constexpr unsigned kMap = 20;   // the register that keeps the address of the mapping

// A guest that opens /dev/fb0 as fd 3 and maps `length` bytes of it at offset with the protection and flags; the address, or the errno, is in x20.
Guest map_fb(uint64_t length, uint64_t prot, uint64_t flags, uint64_t offset = 0, uint64_t open_flags = kOrdwr) {
  Guest c;
  c.sys(NR_openat, {kAtFdcwd, kPath, open_flags, 0}, 19).sys(NR_mmap, {0, length, prot, flags, 3, offset}, kMap);
  return c;
}

void add_fb(Proc &g) {
  g.host_devices = 1;
  g.host.add("/dev", true);
  g.host.add("/dev/fb0", false);
  g.host.files["/dev/fb0"].rdev = kFb;
}

std::vector<armu_device_mapping> listed(const Proc &g) {
  size_t total = 99;
  REQUIRE_EQ(armu_linux_device_mappings(g.p, 0, nullptr, 0, &total), ARMU_OK);
  std::vector<armu_device_mapping> all(total);
  size_t again = 0;
  REQUIRE_EQ(armu_linux_device_mappings(g.p, 0, all.data(), all.size(), &again), ARMU_OK);
  CHECK_EQ(again, total);
  return all;
}

}  // namespace

TEST_CASE("test_a_device_mapping_is_64_bytes") {
  CHECK_EQ(sizeof(armu_device_mapping), 64u);
  CHECK_EQ(offsetof(armu_device_mapping, reserved2), 56u);
}

TEST_CASE("test_mapping_a_device_asks_the_host_and_lists_the_mapping_with_the_identity_of_the_device") {
  Proc g;
  add_fb(g);
  struct { int32_t fd; uint64_t offset, len; uint32_t prot; } asked = {-1, 0, 0, 0};
  g.host.mappable = [&](int32_t fd, uint64_t offset, uint64_t len, uint32_t prot) { asked = {fd, offset, len, prot}; return 0; };
  Guest c = map_fb(8192, kProtRw, kMapShared, 4096);
  c.spin().finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  CHECK_GE(g.x(19), 3);
  CHECK_GT(g.x(kMap), 0);
  CHECK_EQ(asked.fd, (int32_t) g.host.opens.begin()->first);
  CHECK_EQ(asked.offset, 4096u);
  CHECK_EQ(asked.len, 8192u);
  CHECK_EQ(asked.prot, 3u);
  const auto maps = listed(g);
  REQUIRE_EQ(maps.size(), 1u);
  CHECK_EQ(maps[0].pid, kPid);
  CHECK_EQ(maps[0].addr, (uint64_t) g.x(kMap));
  CHECK_EQ(maps[0].len, 8192u);
  CHECK_EQ(maps[0].offset, 4096u);
  CHECK_EQ(maps[0].rdev, kFb);
  CHECK_EQ(maps[0].ino, g.host.files["/dev/fb0"].ino);
  CHECK_EQ(maps[0].prot, 3u);
  CHECK_EQ(maps[0].reserved, 0u);
  CHECK_EQ(maps[0].reserved2, 0u);
}

TEST_CASE("test_a_store_of_the_guest_through_a_device_mapping_is_read_by_the_embedder_and_a_write_of_the_embedder_is_loaded_by_the_guest") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.raw({0xd2800541u, 0x39000281u});   // mov x1, #42; strb w1, [x20]
  c.spin();
  c.raw({0x39400682u});                // ldrb w2, [x20, #1]
  c.sys(NR_exit_group, {0});
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  const uint64_t at = (uint64_t) g.x(kMap);
  uint8_t seen[2] = {0xff, 0xff};
  size_t n = 0;
  REQUIRE_EQ(armu_linux_mem_read(g.p, kPid, at, seen, sizeof seen, &n), ARMU_OK);
  CHECK_EQ(n, 2u);
  CHECK_EQ(seen[0], 42);
  CHECK_EQ(seen[1], 0);   // the pages are zeros until somebody writes
  const uint8_t sent = 77;
  REQUIRE_EQ(armu_linux_mem_write(g.p, kPid, at + 1, &sent, 1, &n), ARMU_OK);
  resume(g);
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(2), 77);
}

TEST_CASE("test_munmap_of_part_of_a_device_mapping_shortens_the_list_and_of_the_middle_splits_it") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest d = map_fb(4 * 4096, kProtRw, kMapShared);
  d.mov(1, 4096);
  d.raw({0x8b010280u});
  d.mov(1, 4096);
  d.mov(8, NR_munmap);
  d.raw({0xd4000001u});
  d.spin();
  d.finish();
  g.start(d);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, d);
  const uint64_t at = (uint64_t) g.x(kMap);
  const auto maps = listed(g);
  REQUIRE_EQ(maps.size(), 2u);
  CHECK_EQ(maps[0].addr, at);
  CHECK_EQ(maps[0].len, 4096u);
  CHECK_EQ(maps[0].offset, 0u);
  CHECK_EQ(maps[1].addr, at + 2 * 4096);
  CHECK_EQ(maps[1].len, 2 * 4096u);
  CHECK_EQ(maps[1].offset, 2 * 4096u);
  CHECK_EQ(maps[1].rdev, kFb);
}

TEST_CASE("test_mprotect_changes_the_protection_of_the_listed_part_only") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(2 * 4096, kProtRw, kMapShared);
  c.mov(1, 4096);
  c.raw({0x8b010280u});
  c.mov(1, 4096);
  c.mov(2, kProtR);
  c.mov(8, NR_mprotect);
  c.raw({0xd4000001u});
  c.spin();
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  const auto maps = listed(g);
  REQUIRE_EQ(maps.size(), 2u);
  CHECK_EQ(maps[0].prot, 3u);
  CHECK_EQ(maps[1].prot, 1u);
  CHECK_EQ(maps[1].offset, 4096u);
}

TEST_CASE("test_a_host_that_has_no_mappable_answers_enodev") {
  Proc g;
  add_fb(g);
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
  CHECK_EQ(g.x(kMap), -kEnodev);
  CHECK_EQ(listed(g).size(), 0u);
}

TEST_CASE("test_a_refusal_of_the_host_is_the_answer_of_mmap_and_maps_nothing") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return -ARMU_ERRNO_EINVAL; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.x(kMap), -kEinval);
  CHECK_EQ(listed(g).size(), 0u);
}

TEST_CASE("test_without_the_flag_a_character_device_is_not_mappable_and_the_host_is_not_asked") {
  Proc g;
  add_fb(g);
  g.host_devices = 0;
  uint32_t calls = 0;
  g.host.mappable = [&](int32_t, uint64_t, uint64_t, uint32_t) { calls++; return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.x(kMap), -kEnodev);
  CHECK_EQ(calls, 0u);
}

TEST_CASE("test_a_device_of_major_1_is_served_by_the_layer_and_not_listed") {
  Proc g;
  add_fb(g);
  g.host.add("/dev/zero", false);
  g.host.files["/dev/zero"].rdev = kZero;
  uint32_t calls = 0;
  g.host.mappable = [&](int32_t, uint64_t, uint64_t, uint32_t) { calls++; return 0; };
  Guest c = map_fb(4096, kProtRw, kMapPrivate);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/zero");
  g.run();
  CHECK_GT(g.x(kMap), 0);
  CHECK_EQ(calls, 0u);
  CHECK_EQ(listed(g).size(), 0u);
}

TEST_CASE("test_a_shared_writable_mapping_of_a_device_needs_a_descriptor_open_for_reading_and_writing") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared, 0, kOrdonly);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.x(kMap), -kEacces);
}

TEST_CASE("test_a_private_mapping_of_a_device_stops_the_run_by_name") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapPrivate);
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_UNIMPLEMENTED);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mmap a private mapping of a device of the host");
}

TEST_CASE("test_fork_of_a_process_with_a_writable_device_mapping_stops_the_run_by_name") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.fork(21).finish();
  c.parent().finish();
  g.start(c, kSmallMem);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_UNIMPLEMENTED);
}

TEST_CASE("test_mremap_that_grows_a_device_mapping_stops_the_run_by_name") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.raw({kMovX0X20});
  c.mov(1, 4096);
  c.mov(2, 8192);
  c.mov(3, 1);
  c.mov(8, NR_mremap);
  c.raw({0xd4000001u});
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_UNIMPLEMENTED);
}

TEST_CASE("test_a_write_to_the_device_while_it_is_mapped_does_not_stop_the_run") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.sys(NR_write, {3, kBuf, 1}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_EXIT);
}

TEST_CASE("test_the_list_is_paged_and_never_written_past_the_capacity") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.sys(NR_mmap, {0, 4096, kProtRw, kMapShared, 3, 4096}, 21).spin().finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  armu_device_mapping two[2];
  memset(two, 0xee, sizeof two);
  size_t total = 0;
  REQUIRE_EQ(armu_linux_device_mappings(g.p, 1, two, 1, &total), ARMU_OK);
  CHECK_EQ(total, 2u);
  CHECK_EQ(two[0].pid, kPid);
  CHECK_EQ(two[1].pid, (int64_t) 0xeeeeeeeeeeeeeeeell);
  CHECK_EQ(armu_linux_device_mappings(nullptr, 0, two, 1, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_device_mappings(g.p, 0, nullptr, 1, &total), ARMU_ERR_ARG);
  CHECK_EQ(armu_linux_device_mappings(g.p, 0, two, 1, nullptr), ARMU_ERR_ARG);
}

TEST_CASE("test_munmap_of_the_whole_device_mapping_empties_the_list") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(2 * 4096, kProtRw, kMapShared);
  c.raw({kMovX0X20});
  c.mov(1, 2 * 4096);
  c.mov(8, NR_munmap);
  c.raw({0xd4000001u});
  c.spin();
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  CHECK_EQ(listed(g).size(), 0u);
}

TEST_CASE("test_mremap_that_shrinks_a_device_mapping_shortens_the_list") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(2 * 4096, kProtRw, kMapShared);
  c.raw({kMovX0X20});
  c.mov(1, 2 * 4096);
  c.mov(2, 4096);
  c.mov(3, 0);
  c.mov(8, NR_mremap);
  c.raw({0xd4000001u});
  c.spin();
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  const auto maps = listed(g);
  REQUIRE_EQ(maps.size(), 1u);
  CHECK_EQ(maps[0].addr, (uint64_t) g.x(kMap));
  CHECK_EQ(maps[0].len, 4096u);
}

TEST_CASE("test_execve_drops_the_device_mappings") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest next;
  next.spin();
  const auto image = elf_of(next.code);
  g.host.add("/next", false, {image.begin(), image.end()});
  g.host.files.at("/next").exec = true;
  Guest c = map_fb(4096, kProtRw, kMapShared);
  c.sys(NR_execve, {kPath + 0x20, 0, 0}, 21).finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.put_str(kPath + 0x20, "/next");
  CHECK_EQ(g.step(1 << 16), ARMU_LINUX_YIELD);
  CHECK_EQ(listed(g).size(), 0u);
}

TEST_CASE("test_an_answer_of_mappable_that_is_no_errno_stops_the_run_with_the_host") {
  for (const int32_t answer : {1, -5000}) {
    CAPTURE(answer);
    Proc g;
    add_fb(g);
    g.host.mappable = [&](int32_t, uint64_t, uint64_t, uint32_t) { return answer; };
    Guest c = map_fb(4096, kProtRw, kMapShared);
    c.finish();
    g.start(c);
    g.put_str(kPath, "/dev/fb0");
    g.run();
    CHECK_EQ(g.result, ARMU_LINUX_STOP);
    CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_HOST);
    CHECK_EQ(listed(g).size(), 0u);
  }
}

TEST_CASE("test_mprotect_to_write_over_a_mapping_of_a_descriptor_open_for_reading_answers_eacces") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtR, kMapShared, 0, kOrdonly);
  c.raw({kMovX0X20});
  c.mov(1, 4096);
  c.mov(2, kProtRw);
  c.mov(8, NR_mprotect);
  c.raw({0xd4000001u, 0xaa0003f5u});   // svc; mov x21, x0
  c.spin();
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  to_pause(g, c);
  CHECK_EQ(g.x(21), -kEacces);
  const auto maps = listed(g);
  REQUIRE_EQ(maps.size(), 1u);
  CHECK_EQ(maps[0].prot, 1u);
}

TEST_CASE("test_mprotect_to_write_over_a_mapping_that_the_host_granted_read_only_stops_the_run_by_name") {
  Proc g;
  add_fb(g);
  g.host.mappable = [](int32_t, uint64_t, uint64_t, uint32_t) { return 0; };
  Guest c = map_fb(4096, kProtR, kMapShared);
  c.raw({kMovX0X20});
  c.mov(1, 4096);
  c.mov(2, kProtRw);
  c.mov(8, NR_mprotect);
  c.raw({0xd4000001u});
  c.finish();
  g.start(c);
  g.put_str(kPath, "/dev/fb0");
  g.run();
  CHECK_EQ(g.result, ARMU_LINUX_STOP);
  CHECK_EQ(g.out.reason, (uint32_t) ARMU_STOP_UNIMPLEMENTED);
  CHECK_EQ(std::string(armu_linux_message(g.p)), "unimplemented mprotect PROT_WRITE over a device mapping that the host granted read-only");
}
