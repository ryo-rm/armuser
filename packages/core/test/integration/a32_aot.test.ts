import { assert } from 'vitest';
import { packAot, readAot } from '@armuser/core';
import { wasiTest as test } from '../../../../tests/support/a32_wasi.ts';

test.for([
  ['Compiled ARM and Thumb stops match the interpreter', 'a32::tests::aot::arm_compiled_stops'],
  ['A helper reports the syscall instruction and its address', 'a32::tests::aot::arm_helper_entry'],
  ['Compiled execution handles the end of a page', 'a32::tests::aot::arm_compiled_page_end'],
  ['Compiled Thumb code preserves IT state', 'a32::tests::aot::arm_compiled_it'],
  ['A branch respects its position in an IT block', 'a32::tests::aot::arm_compiled_it_last'],
  ['Compiled branches link across pages', 'a32::tests::aot::arm_compiled_links'],
  ['Links respect execute permissions', 'a32::tests::aot::arm_compiled_link_permissions'],
  ['Links preserve live IT state', 'a32::tests::aot::arm_compiled_link_live_it'],
  ['Links handle a refused destination', 'a32::tests::aot::arm_compiled_link_refused'],
  ['Links miss when the instruction set changes', 'a32::tests::aot::arm_compiled_link_other_set_misses'],
  ['A64 page keys include the code identity', 'jit::key::page::a64_page_key'],
  ['ARM branch sites identify their targets', 'jit::arm::dispatch::branch_sites'],
  ['Compare branches select the correct target', 'jit::arm::dispatch::compare_branch'],
  ['ARM page keys include the code identity', 'jit::key::page::arm_page_key'],
])('%s', ([, entry], { runWasi }) => {
  runWasi('producer', entry);
});

test('The ARM custom section identifies the recorded page', ({ runWasi }) => {
  const arm = runWasi('producer', 'a32::tests::aot::arm_record_page');
  assert.isDefined(arm);
  const [section] = WebAssembly.Module.customSections(new WebAssembly.Module(arm.code.slice()), 'arm');
  assert.equal(section.byteLength, 17);
  const sectionKey = new DataView(section);
  assert.equal(sectionKey.getUint8(0), 2);
  assert.equal(sectionKey.getBigUint64(1, true), BigInt('0x' + arm.key.slice(0, 16)));
  assert.equal(sectionKey.getBigUint64(9, true), BigInt('0x' + arm.key.slice(16)));
});

test('ARM and A64 bundles reject each other’s headers', ({ runWasi }) => {
  const arm = runWasi('producer', 'a32::tests::aot::arm_record_page');
  assert.isDefined(arm);
  const a64 = runWasi('producer', 'a32::tests::aot::a64_record_page');
  assert.isDefined(a64);
  const bundle = new WebAssembly.Module(packAot([arm])[0].slice());
  const wide = new WebAssembly.Module(packAot([a64])[0].slice());
  assert.throws(() => readAot(bundle, a64.header), /its version/);
  assert.throws(() => readAot(wide, arm.header), /its version/);
});

test('The AOT engine runs an installed ARM page with its recorded key', ({ runWasi }) => {
  const arm = runWasi('producer', 'a32::tests::aot::arm_record_page');
  assert.isDefined(arm);
  const bundle = new WebAssembly.Module(packAot([arm])[0].slice());
  const { key } = readAot(bundle, arm.header).pages[0];
  runWasi('consumer', 'a32::tests::aot::arm_installed_page', {
    ARMUSER_TEST_KEY0: BigInt('0x' + key.slice(0, 16)).toString(),
    ARMUSER_TEST_KEY1: BigInt('0x' + key.slice(16)).toString(),
  }, bundle);
});
