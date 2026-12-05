# Running a Linux program from C

`run_static.c` gives the guest a directory as its root and runs arm64 BusyBox there. The example runs `cat /hello.txt` and checks the file's contents and the guest's exit status.
After [setting up the native toolchain](../../CONTRIBUTING.md#set-up-a-checkout), run these commands from the repository root. CTest fetches the pinned static BusyBox and supplies the [guest root](root/).

```sh
mise exec -- cmake --preset native
mise exec -- ctest --preset native -R '^example_run_static$' --no-tests=error
```
