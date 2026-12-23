import { wasiTest as test } from '../../../../tests/support/a32_wasi.mjs';

test('An ARM session records and installs compiled pages', ({ runWasi }) => {
  runWasi('linux', 'jit::on::tests::arm_session_recording_and_aot');
});

test('Signal return restores execution inside an IT block', ({ runWasi }) => {
  runWasi('linux', 'jit::on::tests::arm_sigreturn_inside_it');
});
