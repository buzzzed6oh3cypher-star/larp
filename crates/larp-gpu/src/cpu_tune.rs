//! Optional hybrid-CPU policy. Background cache I/O only, never the
//! render, submission, relay or memory refresh threads.
use std::sync::OnceLock;
pub(crate) fn wide_workers(default: usize) -> usize {
    std::env::var("LARP_WIDE_WORKERS").ok()
        .and_then(|s| s.trim().parse::<usize>().ok())
        .filter(|&n| (1..=6).contains(&n)).unwrap_or(default)
}
/// Decode documented variable-sized SYSTEM_CPU_SET_INFORMATION records.
/// Keep parked CPUs (Windows may unpark them), omit other-process
/// allocations and real-time reservations. No pinning on uniform CPUs.
fn efficiency_sets(data: &[u8]) -> Option<Vec<u32>> {
    let mut found = Vec::new();
    let mut at:usize = 0;
    while at < data.len() {
        let header=data.get(at..at.checked_add(8)?)?;
        let size=u32::from_le_bytes(header[0..4].try_into().ok()?) as usize;
        let kind=u32::from_le_bytes(header[4..8].try_into().ok()?);
        if size < 8 {return None;}
        let record=data.get(at..at.checked_add(size)?)?;
        if kind == 0 {
            if size < 20 {return None;}
            let flags=record[19];
            if (flags & 2 == 0 || flags & 4 != 0) && flags & 8 == 0 {
                found.push((record[18],u32::from_le_bytes(record[8..12].try_into().ok()?)));
            }
        }
        at += size;
    }
    let lo=found.iter().map(|p|p.0).min()?;
    let hi=found.iter().map(|p|p.0).max()?;
    if lo == hi {return None;}
    let mut ids:Vec<u32>=found.into_iter().filter_map(|(class,id)|(class==lo).then_some(id)).collect();
    ids.sort_unstable(); ids.dedup();
    (ids.len()>=2).then_some(ids)
}
fn query() -> Option<Vec<u32>> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation,SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes=0u32;
    // SAFETY: size query followed by aligned initialized storage.
    unsafe {GetSystemCpuSetInformation(std::ptr::null_mut(),0,&mut bytes,GetCurrentProcess(),0);}
    if bytes==0 || bytes>1_048_576 {return None;}
    let mut buffer=vec![0u64;(bytes as usize).div_ceil(8)];
    let mut returned=0;
    let ok=unsafe{GetSystemCpuSetInformation(buffer.as_mut_ptr().cast::<SYSTEM_CPU_SET_INFORMATION>(),bytes,&mut returned,GetCurrentProcess(),0)};
    if ok==0 || returned==0 || returned>bytes {return None;}
    let data=unsafe{std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(),returned as usize)};
    efficiency_sets(data)
}
pub(crate) fn background(role: &'static str) {
    static ON:OnceLock<bool>=OnceLock::new();
    static SETS:OnceLock<Option<Vec<u32>>>=OnceLock::new();
    if !*ON.get_or_init(||larp_core::switch::on("LARP_CPU_HYBRID") && !crate::host::on_wine()) {return;}
    let sets=SETS.get_or_init(||{
        let sets=query();
        tracing::info!(efficiency_cpu_sets=?sets,"CPU tuning: hybrid topology");
        sets
    });
    let Some(ids)=sets else{return;};
    use windows_sys::Win32::System::Threading::{GetCurrentThread,SetThreadSelectedCpuSets};
    // SAFETY: select discovered sets for the calling background thread only.
    let ok=unsafe{SetThreadSelectedCpuSets(GetCurrentThread(),ids.as_ptr(),ids.len() as u32)};
    if ok!=0 {tracing::info!(role,cpu_sets=?ids,"CPU tuning: background E-core selection");}
    else {tracing::warn!(role,"CPU tuning: CPU set assignment failed; retaining OS scheduling");}
}
#[cfg(test)]
mod tests {
    use super::*;
    fn record(id:u32,class:u8,flags:u8)->Vec<u8>{
        let mut r=vec![0;32];r[0..4].copy_from_slice(&32u32.to_le_bytes());r[8..12].copy_from_slice(&id.to_le_bytes());r[18]=class;r[19]=flags;r
    }
    #[test]
    fn hybrid_lowest_available_class(){
        let mut data=record(256,1,0);
        data.extend(record(268,0,1));data.extend(record(269,0,0));data.extend(record(270,0,2));data.extend(record(271,0,8));
        assert_eq!(efficiency_sets(&data),Some(vec![268,269]));
    }
    #[test]
    fn homogeneous_and_invalid_fallback(){
        let mut data=record(1,1,0);data.extend(record(2,1,0));
        assert_eq!(efficiency_sets(&data),None);
        assert_eq!(efficiency_sets(&data[..31]),None);
        assert_eq!(efficiency_sets(&[0;8]),None);
    }
    #[test]
    fn actual_cpu_sets(){
        if let Some(ids)=query(){
            use windows_sys::Win32::System::Threading::{GetCurrentThread,GetThreadSelectedCpuSets,SetThreadSelectedCpuSets};
            std::thread::spawn(move || unsafe{
                assert_ne!(SetThreadSelectedCpuSets(GetCurrentThread(),ids.as_ptr(),ids.len() as u32),0);
                let mut read=vec![0;ids.len()];let mut n=0;
                assert_ne!(GetThreadSelectedCpuSets(GetCurrentThread(),read.as_mut_ptr(),read.len() as u32,&mut n),0);
                read.truncate(n as usize);read.sort_unstable();
                assert_eq!(read,ids);
                println!("Verified E-core CPU sets: {read:?}");
                assert_ne!(SetThreadSelectedCpuSets(GetCurrentThread(),std::ptr::null(),0),0);
            }).join().unwrap();
        }
    }
}
