use super::*;

// The running claim excludes both runs and competing register calls. No register
// borrow is formed while a callback might be using the CPU on another thread.
struct Call<'a> {
    gate: Gate<'a>,
    _held: crate::engine::Running<'a>,
}
impl<'a> Call<'a> {
    // A non-null CPU and its engine are live for the duration of the claim.
    unsafe fn acquire(c: *mut RawCpu) -> Result<Self, i32> {
        if c.is_null() {
            return Err(ARMU_ERR_ARG);
        }
        // SAFETY: Gate touches only shared state of the live CPU.
        let gate = unsafe { RawCpu::gate(c) };
        let held = gate.enter_call().ok_or(ARMU_ERR_BUSY)?;
        Ok(Self { gate, _held: held })
    }

    fn a64(&mut self) -> Result<&mut CpuState, i32> {
        // SAFETY: The claim is exclusive. state_ptr rejects a CPU with the other bank active.
        unsafe { RawCpu::state_ptr(self.gate.handle()).as_mut() }.ok_or(ARMU_ERR_ARG)
    }

    fn clear(&mut self) {
        // SAFETY: No runner can hold the monitor during this claim.
        unsafe { RawCpu::clear_monitor(self.gate.handle()) }
    }

    fn text(&self) -> [u8; 128] {
        // SAFETY: The claim prevents concurrent changes until the copy completes.
        unsafe { RawCpu::text(self.gate.handle()) }
    }

    #[cfg(feature = "aarch32")]
    fn arm(&mut self, f: impl FnOnce(&mut crate::a32::State) -> i32) -> i32 {
        if !self.gate.engine().aarch32 {
            return ARMU_ERR_ARG;
        }
        // SAFETY: The exclusive claim covers the ARM bank and context for this call.
        let (mut regs, _, _) = unsafe { RawCpu::parts(self.gate.handle()) };
        f(regs.arm_state())
    }
}
#[cfg(feature = "aarch32")]
#[repr(C)]
pub struct ArmState {
    r: [u32; 16],
    d: [u64; 32],
    cpsr: u32,
    fpscr: u32,
    tpidruro: u32,
    reserved: u32,
}

/// Copy the stopped CPU's registers in either direction, validating writes before committing.
///
/// # Safety
/// A non-null CPU must be live. Supply a readable register block for writes and a writable one for reads.
#[cfg(feature = "aarch32")]
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_aarch32_state(c: *mut RawCpu, regs: *mut ArmState, write: u32) -> i32 {
    let Some(regs) = core::ptr::NonNull::new(regs) else { return ARMU_ERR_ARG };
    if write > 1 {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The CPU stays live for this register transfer.
    let mut call = match unsafe { Call::acquire(c) } {
        Ok(call) => call,
        Err(code) => return code,
    };
    let result = call.arm(|state| {
        if write == 0 {
            let value = ArmState { r: state.r, d: state.d, cpsr: state.cpsr(), fpscr: state.fpscr(), tpidruro: state.tpidruro, reserved: 0 };
            // SAFETY: The caller reserves a register block for a read.
            unsafe { regs.as_ptr().write_unaligned(value) };
            return ARMU_OK;
        }
        // SAFETY: The caller initialized the register block for a write.
        let v = unsafe { regs.as_ptr().read_unaligned() };
        let mut next = state.clone();
        if v.reserved != 0 || next.restore(v.r, v.cpsr).is_err() || next.restore_vfp(v.d, v.fpscr).is_err() {
            return ARMU_ERR_ARG;
        }
        next.tpidruro = v.tpidruro;
        if !next.valid() {
            return ARMU_ERR_ARG;
        }
        *state = next;
        ARMU_OK
    });
    if write == 1 && result == ARMU_OK {
        call.clear();
    }
    result
}

/// `armu_cpu_free`: frees a cpu that does not run.
///
/// # Safety
/// The caller gives up a stopped CPU with no outstanding uses, or passes null.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_free(c: *mut RawCpu) {
    // SAFETY: The caller surrenders the stopped CPU.
    unsafe { cpu_free(c) }
}

/// `armu_cpu_state_ptr`: the registers of the cpu; null for a null handle.
///
/// # Safety
/// Keep the CPU and engine live while using the pointer. Access the registers only as permitted by cpu.h.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_state_ptr(c: *mut RawCpu) -> *mut CpuState {
    if c.is_null() {
        return null_mut();
    }
    // SAFETY: The live handle owns the selected bank. No register is borrowed here.
    unsafe { RawCpu::state_ptr(c) }
}

/// `armu_cpu_request_stop`: ends the run of the cpu, or its next one, at a check point; from any thread.
///
/// # Safety
/// A supplied CPU must remain live during the request.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_request_stop(c: *mut RawCpu) {
    if c.is_null() {
        return;
    }
    // SAFETY: The live CPU retains its shared stop word.
    unsafe { RawCpu::shared(c) }.request_stop();
}

/// `armu_cpu_clear_exclusive`: forgets the address a load-exclusive marked.
///
/// # Safety
/// A supplied CPU and engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_clear_exclusive(c: *mut RawCpu) {
    // SAFETY: The handle stays live. A callback cannot acquire its own running CPU.
    if let Ok(mut call) = unsafe { Call::acquire(c) } {
        call.clear();
    }
}

/// `armu_sysreg_read`: the value an `mrs` of the system register reads.
///
/// # Safety
/// A supplied CPU must be live and val must be null or writable for one word.
#[no_mangle]
pub unsafe extern "C" fn armu_sysreg_read(c: *mut RawCpu, enc: u32, val: *mut u64) -> i32 {
    let Ok(enc) = u16::try_from(enc) else { return ARMU_ERR_ARG };
    // SAFETY: The caller supplies space for the result.
    let Some(out) = (unsafe { Output::new(val) }) else { return ARMU_ERR_ARG };
    // SAFETY: The CPU remains live for the call.
    let mut call = match unsafe { Call::acquire(c) } {
        Ok(call) => call,
        Err(code) => return code,
    };
    let set = call.gate.engine().features();
    let Ok(state) = call.a64() else { return ARMU_ERR_ARG };
    let Some(value) = sysreg_read(state, u32::from(enc), set) else { return ARMU_ERR_ARG };
    out.write(value);
    ARMU_OK
}

/// `armu_sysreg_write`: what an `msr` to the system register does.
///
/// # Safety
/// A supplied CPU and engine must remain live for this call.
#[no_mangle]
pub unsafe extern "C" fn armu_sysreg_write(c: *mut RawCpu, enc: u32, val: u64) -> i32 {
    // SAFETY: The CPU remains live for the call. Busy takes precedence over a bad write encoding.
    let mut call = match unsafe { Call::acquire(c) } {
        Ok(call) => call,
        Err(code) => return code,
    };
    let Ok(enc) = u16::try_from(enc) else { return ARMU_ERR_ARG };
    let set = call.gate.engine().features();
    let Ok(state) = call.a64() else { return ARMU_ERR_ARG };
    if sysreg_write(state, u32::from(enc), val, set) {
        ARMU_OK
    } else {
        ARMU_ERR_ARG
    }
}

/// `armu_event_text`: copies the name of the last fault and returns its full length.
///
/// # Safety
/// A supplied CPU must remain live. A non-null buffer must have room for n bytes.
#[no_mangle]
pub unsafe extern "C" fn armu_event_text(c: *const RawCpu, buf: *mut u8, n: usize) -> usize {
    // SAFETY: Only atomic shared state is accessed until the CPU is claimed.
    let text = unsafe { Call::acquire(c.cast_mut()) }.map_or([0; 128], |call| call.text());
    let len = text.iter().position(|&b| b == 0).unwrap_or(text.len());
    if !buf.is_null() && n != 0 {
        let k = len.min(n - 1);
        // SAFETY: The local copy is disjoint and k leaves space for the terminator.
        unsafe {
            core::ptr::copy_nonoverlapping(text.as_ptr(), buf, k);
            buf.add(k).write(0);
        }
    }
    len
}

/// `armu_cpu_call_chain`: the program counter of a cpu that does not run and the return addresses of its frame records.
///
/// # Safety
/// A supplied CPU must remain live. Reserve cap output words and one count without overlapping CPU state.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_call_chain(c: *mut RawCpu, out: *mut u64, cap: usize, n: *mut usize) -> i32 {
    if c.is_null() || (cap != 0 && out.is_null()) || core::alloc::Layout::array::<u64>(cap).is_err() {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The caller reserves a word for the count before any walk begins.
    let Some(n) = (unsafe { Output::new(n) }) else { return ARMU_ERR_ARG };
    n.write(0);
    // SAFETY: The handle remains live until the walk completes.
    let mut call = match unsafe { Call::acquire(c) } {
        Ok(call) => call,
        Err(code) => return code,
    };
    let engine = call.gate.engine();
    let Ok(state) = call.a64() else { return ARMU_ERR_ARG };
    let count = walk(engine, state, cap, |offset, words| {
        // SAFETY: The batch ends within cap. Copy bytes so the output needs no initial contents or alignment.
        unsafe { core::ptr::copy_nonoverlapping(words.as_ptr().cast::<u8>(), out.add(offset).cast::<u8>(), core::mem::size_of_val(words)) };
    });
    n.write(count);
    ARMU_OK
}

/// `armu_cpu_run`: runs the cpu until an event.
///
/// # Safety
/// A supplied CPU must remain live throughout the run. Reserve one event for delivery.
#[no_mangle]
pub unsafe extern "C" fn armu_cpu_run(c: *mut RawCpu, budget: u64, flags: u32, ev: *mut RawEvent) -> i32 {
    if c.is_null() {
        return ARMU_ERR_ARG;
    }
    // SAFETY: The supplied output is writable after the run releases the CPU.
    let Some(ev) = (unsafe { Output::new(ev) }) else { return ARMU_ERR_ARG };
    // SAFETY: A live CPU exposes only shared fields until enter succeeds.
    let gate = unsafe { RawCpu::gate(c) };
    let running = match enter(&gate, flags) {
        Ok(r) => r,
        Err(code) => return code,
    };
    // SAFETY: The running claim grants this thread exclusive registers and context.
    let (mut st, cx, _) = unsafe { RawCpu::parts(c) };
    status(cpu_run_entered(&mut st, cx, gate, running, budget, flags, |event| ev.write(event)))
}

// The C array may be uninitialized. Let the safe walker fill local words and
// copy only the reported prefix. A full batch resumes at its last PC.
fn walk(engine: &RawEngine, state: &CpuState, cap: usize, mut write: impl FnMut(usize, &[u64])) -> usize {
    let mut batch = [0u64; 32];
    let (mut pc, mut fp) = (state.pc, state.x[29]);
    let mut written = 0;
    while written < cap {
        let len = batch.len().min(cap - written);
        let Some(room) = batch.get_mut(..len) else { break };
        let n = crate::chain::call_chain(pc, fp, room, |addr| {
            let mut record = [0u8; 16];
            if memory::read(engine, addr, Vol::of_slice(&mut record)) != ARMU_OK {
                return None;
            }
            let (prev, _) = record.split_first_chunk::<8>()?;
            let next = u64::from_le_bytes(*prev);
            fp = if next > addr { next } else { 0 };
            Some(record)
        });
        let Some(words) = room.get(..n) else { break };
        write(written, words);
        written += n;
        if n != len || written == cap || fp == 0 {
            break;
        }
        let Some(&last) = words.last() else { break };
        pc = last;
        written -= 1;
    }
    written
}
