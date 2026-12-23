use armuser_core::{__private::a32::Engine, ffi::*};
use std::{fs, path::PathBuf};

#[test]
#[ignore = "requires the ELF and stdout from the ARM host"]
fn pi_hello() {
    let dir = PathBuf::from(std::env::var_os("ARMUSER_A32_RECORDING").expect("set ARMUSER_A32_RECORDING to the Pi recording directory"));
    for name in ["hello", "thumb-hello"] {
        run_hello(&dir, name);
    }
}

fn run_hello(dir: &std::path::Path, name: &str) {
    let file = fs::read(dir.join(name)).expect("missing Pi hello ELF");
    let image = armuser_elf::__a32::inspect(&file).unwrap();
    assert_eq!(image.entry.cpsr() & 32 != 0, name == "thumb-hello");
    let mut m = Engine::new_a32().unwrap();
    image.load_into(&mut m).unwrap();
    let mut cpu = m.new_a32_cpu().unwrap();
    *cpu = image.entry;
    let mut output = Vec::new();
    for _ in 0..32 {
        let ev = cpu.run(32, 0).unwrap();
        assert_eq!((ev.kind, ev.code), (ARMU_EV_SYSCALL, 0));
        let r = &mut cpu.r;
        match r[7] {
            4 => {
                assert_eq!(r[0], 1);
                let size = r[2] as usize;
                assert!(size <= 4096);
                let mut buf = vec![0; size];
                m.read(u64::from(r[1]), &mut buf).unwrap();
                output.extend(buf);
                r[0] = size as u32;
            }
            1 => {
                assert_eq!(r[0], 0);
                assert!(!output.is_empty());
                assert_eq!(output, fs::read(dir.join(format!("{name}.stdout"))).expect("missing Pi stdout"));
                return;
            }
            n => panic!("unexpected syscall {n}"),
        }
    }
    panic!("hello did not exit");
}
