// The installed hooks and the calls into the embedder's callbacks. A callback may call back into the API, also to add or delete hooks, so the list is
// walked by index and a deleted hook stays in place, marked, until no walk is in progress.
use crate::emu::Uc;
use core::ffi::c_void;

#[derive(Clone, Copy)]
pub struct Hook {
    pub id: usize,
    pub types: u32,
    pub callback: *const c_void,
    pub user: *mut c_void,
    pub begin: u64,
    pub end: u64,
    pub insn: i32, // UC_HOOK_INSN: the uc_arm64_insn
    pub dead: bool,
}

// uc_arm64_cp_reg
#[repr(C)]
pub struct CpReg {
    pub crn: u32,
    pub crm: u32,
    pub op0: u32,
    pub op1: u32,
    pub op2: u32,
    pub val: u64,
}

type CodeFn = unsafe extern "C" fn(*mut Uc, u64, u32, *mut c_void);
type IntrFn = unsafe extern "C" fn(*mut Uc, u32, *mut c_void);
type InvalidFn = unsafe extern "C" fn(*mut Uc, *mut c_void) -> bool;
type MemFn = unsafe extern "C" fn(*mut Uc, u32, u64, i32, i64, *mut c_void);
type EventMemFn = unsafe extern "C" fn(*mut Uc, u32, u64, i32, i64, *mut c_void) -> bool;
type SysFn = unsafe extern "C" fn(*mut Uc, i32, *const CpReg, *mut c_void) -> u32;

impl Uc {
    fn handle(&self) -> *mut Uc {
        self as *const Uc as *mut Uc
    }
    // The union of the types of the live hooks.
    pub fn hook_types(&self) -> u32 {
        self.hooks.borrow().iter().filter(|h| !h.dead).fold(0, |t, h| t | h.types)
    }
    pub fn hook_add(&self, types: u32, callback: *const c_void, user: *mut c_void, begin: u64, end: u64, insn: i32) -> usize {
        let id = self.next_hook.get();
        self.next_hook.set(id.wrapping_add(1).max(1));
        self.hooks.borrow_mut().push(Hook { id, types, callback, user, begin, end, insn, dead: false });
        id
    }
    pub fn hook_del(&self, id: usize) -> bool {
        let mut hooks = self.hooks.borrow_mut();
        let Some(h) = hooks.iter_mut().find(|h| h.id == id && !h.dead) else { return false };
        h.dead = true;
        if self.walks.get() == 0 {
            hooks.retain(|h| !h.dead);
        }
        true
    }
    // Call f for each live hook of a type in types whose range holds addr (every hook when ranged is false), until f returns true. Returns whether a hook was called and whether one returned true.
    fn each(&self, types: u32, addr: u64, ranged: bool, mut f: impl FnMut(&Hook) -> bool) -> (bool, bool) {
        let (mut called, mut done) = (false, false);
        self.walks.set(self.walks.get() + 1);
        let mut i = 0;
        while !done {
            let Some(h) = self.hooks.borrow().get(i).copied() else { break };
            i += 1;
            if h.dead || h.types & types == 0 || h.callback.is_null() || (ranged && h.begin <= h.end && (addr < h.begin || addr > h.end)) {
                continue;
            }
            called = true;
            done = f(&h);
        }
        self.walks.set(self.walks.get() - 1);
        if self.walks.get() == 0 {
            self.hooks.borrow_mut().retain(|h| !h.dead);
        }
        (called, done)
    }

    // The callback pointers come from uc_hook_add, whose caller promises the callback type of the hook type (unicorn.h).
    pub fn call_code(&self, types: u32, addr: u64, size: u32) {
        self.each(types, addr, true, |h| {
            let f: CodeFn = unsafe { core::mem::transmute(h.callback) };
            unsafe { f(self.handle(), addr, size, h.user) };
            false
        });
    }
    // Returns whether an interrupt hook exists.
    pub fn call_intr(&self, types: u32, pc: u64, intno: u32) -> bool {
        self.each(types, pc, false, |h| {
            let f: IntrFn = unsafe { core::mem::transmute(h.callback) };
            unsafe { f(self.handle(), intno, h.user) };
            false
        })
        .0
    }
    pub fn call_invalid(&self, types: u32, pc: u64) -> bool {
        self.each(types, pc, false, |h| {
            let f: InvalidFn = unsafe { core::mem::transmute(h.callback) };
            unsafe { f(self.handle(), h.user) }
        })
        .1
    }
    pub fn call_mem(&self, types: u32, mem_type: u32, addr: u64, size: u32, value: i64) {
        self.each(types, addr, true, |h| {
            let f: MemFn = unsafe { core::mem::transmute(h.callback) };
            unsafe { f(self.handle(), mem_type, addr, size as i32, value, h.user) };
            false
        });
    }
    pub fn call_event_mem(&self, types: u32, mem_type: u32, addr: u64, size: u32) -> bool {
        self.each(types, addr, true, |h| {
            let f: EventMemFn = unsafe { core::mem::transmute(h.callback) };
            unsafe { f(self.handle(), mem_type, addr, size as i32, 0, h.user) }
        })
        .1
    }
    pub fn call_sys(&self, types: u32, pc: u64, insn: i32, reg: i32, cp: &CpReg) -> bool {
        self.each(types, pc, true, |h| {
            if h.insn != insn {
                return false;
            }
            let f: SysFn = unsafe { core::mem::transmute(h.callback) };
            unsafe { f(self.handle(), reg, cp, h.user) != 0 }
        })
        .1
    }
}
