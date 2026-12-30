#![forbid(unsafe_code)]

use super::*;

const MAP: u64 = 0x10000;
const DIRECT: u64 = 0x20000;

fn epoch(e: &Engine) -> u64 {
    e.raw().lock().code_epoch().1
}

fn decode(e: &Engine, pc: u64) -> Result<u64, Error> {
    e.write(pc, &0xd4200000u32.to_le_bytes())?;
    let mut cpu = e.new_cpu()?;
    cpu.state().pc = pc;
    assert!(matches!(cpu.run(0, RunFlags::NONE), Ok(Event::Fault { fault: crate::FaultKind::Brk, .. })));
    assert!(e.code_cache_bytes() > 0);
    Ok(epoch(e))
}

#[test]
fn decoded_page_removals_advance_epoch() -> Result<(), Error> {
    let e = Engine::new()?;
    let rw = Prot::R | Prot::W;
    e.map(MAP, PAGE * 2, rw | Prot::X)?;
    let before = decode(&e, MAP)?;
    e.write(MAP, &[0])?;
    assert!(epoch(&e) > before, "host write");

    e.write(MAP + PAGE, &0xf9000020u32.to_le_bytes())?; // str x0, [x1]
    let before = decode(&e, MAP)?;
    let mut cpu = e.new_cpu()?;
    cpu.state().pc = MAP + PAGE;
    cpu.state().x[1] = MAP;
    cpu.run(1, RunFlags::NONE)?;
    assert!(epoch(&e) > before, "guest store");

    let before = decode(&e, MAP)?;
    e.protect(MAP, PAGE, rw)?;
    assert!(epoch(&e) > before, "protect");
    e.protect(MAP, PAGE, rw | Prot::X)?;
    let before = decode(&e, MAP)?;
    e.map(MAP, PAGE, rw | Prot::X)?;
    assert!(epoch(&e) > before, "replace mapping");
    let before = decode(&e, MAP)?;
    e.unmap(MAP, PAGE)?;
    assert!(epoch(&e) > before, "unmap");
    let before = decode(&e, MAP + PAGE)?;
    e.set_hostcall_region(MAP + PAGE, 4)?;
    assert!(epoch(&e) > before, "host call");

    direct_epoch(&e, rw)
}

fn direct_epoch(e: &Engine, rw: Prot) -> Result<(), Error> {
    let host = HostAlloc::zeroed(2 * PAGE).ok_or(Error::new(ARMU_ERR_NOMEM))?;
    let span = host.span();
    assert_eq!(
        crate::memory::direct(e.raw(), DIRECT, PAGE, span.sub(0, PAGE).ok_or(Error::new(ARMU_ERR_ARG))?, rw.bits(), Some(host.kept())),
        ARMU_OK
    );
    e.region_set_exec(DIRECT, PAGE, true)?;
    let before = decode(e, DIRECT)?;
    assert_eq!(crate::memory::direct(e.raw(), DIRECT, 2 * PAGE, span, rw.bits(), None), ARMU_OK);
    assert!(epoch(e) > before, "regrow");
    let before = epoch(e);
    e.region_set_exec(DIRECT, PAGE, false)?;
    assert!(epoch(e) > before, "remove exec");

    e.region_set_exec(DIRECT, 2 * PAGE, true)?;
    let before = decode(e, DIRECT)?;
    e.code_invalidate(DIRECT, 2 * PAGE);
    assert!(epoch(e) > before, "cache drop");
    Ok(())
}

#[test]
fn frame_eviction_advances_epoch() -> Result<(), Error> {
    let table = FrameTable::new(1)?;
    table.provide(0)?;
    let e = Engine::new()?.map_frames(DIRECT, &table, Prot::R | Prot::W | Prot::X).map_err(|(_, err)| err)?;
    let before = decode(&e, DIRECT)?;
    e.code_invalidate(DIRECT, PAGE);
    assert!(epoch(&e) > before);
    Ok(())
}
