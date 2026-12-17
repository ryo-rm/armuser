addToLibrary({
  $armuTestRelease: LibraryManager.library.armu_jit_release,
  $armuTestRelease__deps: LibraryManager.library.armu_jit_release__deps,
  armu_jit_release__deps: ['$armuTestRelease', '$armuJitIndex', 'armu_test_observe_release'],
  armu_jit_release: (e, slot, count) => {
    _armu_test_observe_release(armuJitIndex(e), slot, count);
    armuTestRelease(e, slot, count);
  },
});
