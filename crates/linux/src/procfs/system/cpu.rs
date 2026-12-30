use crate::{table, Proc};
use core::fmt::Write;

// The identity of the processor the core is (MIDR_EL1, which a guest reads with mrs).
const MIDR: u32 = 0x410f_d034;
// The core has no generic timer whose rate a kernel would derive this from.
const BOGOMIPS: &str = "100.00";
// The features in the order of their bits, as /proc/cpuinfo of an arm64 kernel names AT_HWCAP and AT_HWCAP2.
const HWCAP: &[&str] = &[
    "fp", "asimd", "evtstrm", "aes", "pmull", "sha1", "sha2", "crc32", "atomics", "fphp", "asimdhp", "cpuid", "asimdrdm", "jscvt", "fcma", "lrcpc",
    "dcpop", "sha3", "sm3", "sm4", "asimddp", "sha512", "sve", "asimdfhm", "dit", "uscat", "ilrcpc", "flagm", "ssbs", "sb", "paca", "pacg",
];
const HWCAP2: &[&str] = &[
    "dcpodp",
    "sve2",
    "sveaes",
    "svepmull",
    "svebitperm",
    "svesha3",
    "svesm4",
    "flagm2",
    "frint",
    "svei8mm",
    "svef32mm",
    "svef64mm",
    "svebf16",
    "i8mm",
    "bf16",
    "dgh",
    "rng",
    "bti",
    "mte",
    "ecv",
    "afp",
    "rpres",
];
// The same for a 32-bit process.
#[cfg(feature = "aarch32")]
const ARM_HWCAP: &[&str] = &[
    "swp",
    "half",
    "thumb",
    "26bit",
    "fastmult",
    "fpa",
    "vfp",
    "edsp",
    "java",
    "iwmmxt",
    "crunch",
    "thumbee",
    "neon",
    "vfpv3",
    "vfpv3d16",
    "tls",
    "vfpv4",
    "idiva",
    "idivt",
    "vfpd32",
    "lpae",
    "evtstrm",
    "fphp",
    "asimdhp",
    "asimddp",
    "asimdfhm",
    "asimdbf16",
    "i8mm",
];
#[cfg(feature = "aarch32")]
const ARM_HWCAP2: &[&str] = &["aes", "pmull", "sha1", "sha2", "crc32", "sb", "ssbs"];

fn names(bits: u64, table: &[&str]) -> String {
    (0..64).zip(table).filter(|(i, _)| bits & (1u64 << i) != 0).map(|(_, name)| format!("{name} ")).collect()
}

impl Proc {
    pub(in crate::procfs) fn cpu_list(&self) -> String {
        match self.processors() {
            1 => "0".to_string(),
            n => format!("0-{}", n.saturating_sub(1)),
        }
    }

    // The highest group of 32 CPUs comes first, without zero padding.
    pub(in crate::procfs) fn cpu_mask(&self, core: Option<u32>) -> String {
        let count = self.processors();
        let last = count.saturating_sub(1);
        let mut mask = String::new();
        for i in (0..=last / 32).rev() {
            let word = match core {
                Some(n) if i == n / 32 => 1u32 << (n % 32),
                Some(_) => 0,
                None if i == last / 32 => u32::MAX >> 31u32.saturating_sub(last % 32),
                None => u32::MAX,
            };
            if mask.is_empty() {
                let _ = write!(mask, "{word:x}");
            } else {
                let _ = write!(mask, ",{word:08x}");
            }
        }
        mask
    }
    // One block per configured processor, in the form the class of the reading process sees.
    pub(super) fn cpuinfo(&self) -> String {
        let (all, all2) = self.core.hwcaps();
        let (model, features) = crate::abi!(
            self,
            (format!("model name\t: ARMv8 Processor rev {} (v8l)\n", MIDR & 0xf), names(all & !(1 << 19), ARM_HWCAP) + &names(all2, ARM_HWCAP2)),
            {
                let (hwcap, hwcap2) = table::visible_hwcaps(all, all2);
                (String::new(), names(hwcap, HWCAP) + &names(hwcap2, HWCAP2))
            }
        );
        (0..self.processors())
            .map(|i| {
                format!(
                    "processor\t: {i}\n{model}BogoMIPS\t: {BOGOMIPS}\nFeatures\t: {features}\nCPU implementer\t: 0x{:02x}\nCPU architecture: 8\nCPU variant\t: 0x{:x}\nCPU part\t: 0x{:03x}\nCPU revision\t: {}\n\n",
                    MIDR >> 24,
                    (MIDR >> 20) & 0xf,
                    (MIDR >> 4) & 0xfff,
                    MIDR & 0xf,
                )
            })
            .collect()
    }
}
