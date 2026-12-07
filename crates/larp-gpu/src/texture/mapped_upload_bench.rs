//! Native D3D12 upload-memory benchmark for the real detile_into path.
//! Run each revision in a separate process with the same adapter and settings:
//! cargo test --release -p larp-gpu --lib mapped_upload_detile_on_hardware -- --ignored --nocapture --test-threads=1
use super::{Part, detile_into, host};
use crate::hostmem::Pool;
use larp_formats::texture::{Desc, Dimension, Layout, Swizzle};
use std::hint::black_box;
use std::time::Instant;
use windows::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter1,
    IDXGIFactory4,
};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::Interface;

fn desc(w: u32, h: u32, levels: u32, bytes: u32, block: u32, swizzle: Swizzle) -> Desc {
    Desc {
        dimension: Dimension::Tex2d,
        width: w,
        height: h,
        depth: 1,
        mips: levels,
        element_bytes: bytes,
        block,
        samples: 1,
        swizzle,
    }
}

#[test]
#[ignore = "native D3D12 mapped-upload benchmark; run isolated with the same hardware"]
fn mapped_upload_detile_on_hardware() {
    let host = host().expect("native D3D12 device");
    let queue: ID3D12CommandQueue = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).unwrap();
        let adapter: IDXGIAdapter1 = factory
            .EnumAdapterByLuid(host.device.GetAdapterLuid())
            .unwrap();
        let d = adapter.GetDesc1().unwrap();
        assert_eq!(d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32, 0);
        eprintln!(
            "upload-detile adapter: {}",
            String::from_utf16_lossy(&d.Description).trim_end_matches('\0')
        );
        host.device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                ..Default::default()
            })
            .unwrap()
    };
    let cases = [
        (
            "4K_BC7_S_all",
            desc(4096, 4096, 13, 16, 4, Swizzle::SW_64KB_S),
            DXGI_FORMAT_BC7_UNORM,
            8,
        ),
        (
            "2K_RGBA8_S_all",
            desc(2048, 2048, 12, 4, 1, Swizzle::SW_64KB_S),
            DXGI_FORMAT_R8G8B8A8_UNORM,
            8,
        ),
        (
            "2K_R8_S_all",
            desc(2048, 2048, 12, 1, 1, Swizzle::SW_64KB_S),
            DXGI_FORMAT_R8_UNORM,
            16,
        ),
        (
            "2K_RGBA8_D_all",
            desc(2048, 2048, 12, 4, 1, Swizzle::SW_64KB_D),
            DXGI_FORMAT_R8G8B8A8_UNORM,
            8,
        ),
        (
            "256_RGBA8_S_all",
            desc(256, 256, 9, 4, 1, Swizzle::SW_64KB_S),
            DXGI_FORMAT_R8G8B8A8_UNORM,
            256,
        ),
        (
            "256_BC7_4K_all",
            desc(256, 256, 7, 16, 4, Swizzle::SW_4KB_S),
            DXGI_FORMAT_BC7_UNORM,
            256,
        ),
    ];
    for (label, d, format, iters) in cases {
        let layout = Layout::new(&d).unwrap();
        let mut tiled = vec![0u8; layout.size as usize];
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        for b in &mut tiled {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = x as u8;
        }
        let mut parts = Vec::new();
        let mut size = 0usize;
        for (i, m) in layout.mips.iter().enumerate() {
            let pitch = (m.width as usize * d.element_bytes as usize).next_multiple_of(256);
            size = size.next_multiple_of(512);
            parts.push(Part {
                mip: i as u32,
                slice: 0,
                rows: m.height,
                footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: size as u64,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: format,
                        Width: (d.width >> i).max(1),
                        Height: (d.height >> i).max(1),
                        Depth: 1,
                        RowPitch: pitch as u32,
                    },
                },
            });
            size += pitch * m.height as usize;
        }
        // The independent offset API computes expected texels, including mip tails.
        // Row/placement padding must remain untouched. Do not read upload memory on the CPU.
        let mut expected = vec![0xa7; size];
        let eb = d.element_bytes as usize;
        for (i, (p, m)) in parts.iter().zip(&layout.mips).enumerate() {
            for y in 0..m.height {
                for x in 0..m.width {
                    let at = layout.offset(i as u32, x, y, 0).unwrap() as usize;
                    let to = p.footprint.Offset as usize
                        + y as usize * p.footprint.Footprint.RowPitch as usize
                        + x as usize * eb;
                    expected[to..to + eb].copy_from_slice(&tiled[at..at + eb]);
                }
            }
        }
        let (upload, ptr) = host.upload_buffer(Pool::Upload, size as u64).unwrap();
        // SAFETY: the production upload allocator mapped this whole live buffer.
        unsafe { std::ptr::write_bytes(ptr, 0xa7, size) };
        assert!(detile_into(&layout, &tiled, ptr, &parts));
        let mut times = [0f64; 15];
        for t in &mut times {
            let began = Instant::now();
            for _ in 0..iters {
                assert!(detile_into(
                    &layout,
                    black_box(&tiled),
                    black_box(ptr),
                    &parts
                ));
            }
            // Include completion of pending CPU stores, rather than timing only issue.
            std::sync::atomic::fence(std::sync::atomic::Ordering::SeqCst);
            *t = began.elapsed().as_secs_f64() * 1e6 / iters as f64;
        }
        times.sort_by(f64::total_cmp);
        let readback = host.read_back_buffer(Pool::ReadBack, size as u64).unwrap();
        let list = host.new_list().expect("graphics list");
        // SAFETY: upload and readback buffers remain alive through the fence.
        unsafe {
            upload.Unmap(0, None);
            list.list
                .CopyBufferRegion(&readback, 0, &upload, 0, size as u64);
        }
        list.close();
        unsafe {
            let fence: ID3D12Fence = host.device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
            let event = CreateEventW(None, false, false, None).unwrap();
            queue.ExecuteCommandLists(&[Some(list.list.cast().unwrap())]);
            queue.Signal(&fence, 1).unwrap();
            fence.SetEventOnCompletion(1, event).unwrap();
            let result = WaitForSingleObject(event, 10_000);
            CloseHandle(event).unwrap();
            assert_eq!(result, WAIT_OBJECT_0);
            assert_eq!(fence.GetCompletedValue(), 1);
            host.device.GetDeviceRemovedReason().unwrap();
            let mut data = std::ptr::null_mut();
            readback
                .Map(
                    0,
                    Some(&D3D12_RANGE {
                        Begin: 0,
                        End: size,
                    }),
                    Some(&mut data),
                )
                .unwrap();
            let actual = std::slice::from_raw_parts(data.cast::<u8>(), size);
            let mismatch = actual.iter().zip(&expected).position(|(a, b)| a != b);
            readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            assert_eq!(
                mismatch, None,
                "{label}: GPU readback of upload bytes differs"
            );
        }
        assert_eq!(host.log_messages(), None, "D3D12 validation error");
        eprintln!(
            "mapped_upload_detile,{label},bytes={size},median_us={:.3},p10_us={:.3},p90_us={:.3}",
            times[7], times[1], times[13]
        );
    }
}
