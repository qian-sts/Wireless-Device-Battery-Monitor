//! DaiLing G3 (3654:5055) 2.4 GHz headset.
//!
//! The receiver keeps the battery protocol on MI_04 Col03 (64-byte reports, usage FF05:0001)
//! and needs a 3-byte init report `C1 00 00` on MI_04 Col04 (usage 000B:0005). After a 6-step
//! handshake and a subscribe request (CMD 0x0F on channels FF07/FF08) the receiver pushes the
//! level on Col03:
//!
//!   CE EE 80 00 08 00 FF 07 04 07 <level> 00 00 AA
//!
//! Everything is written over the control pipe with HidD_SetOutputReport, not WriteFile.
//! Protocol reverse-engineered by USB capture; also posted to issue #516.
//! Build re-triggered after enabling GitHub Actions on the fork.

use std::ffi::c_void;

use windows::Win32::Devices::HumanInterfaceDevice::HidD_SetOutputReport;
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::core::HSTRING;

use crate::device::{DeviceKind, DeviceStatus, PollContext};
use crate::hid::HidDev;
use crate::util::sleep_ms;

const VID: u16 = 0x3654;
const PID: u16 = 0x5055;

const HANDSHAKE: [[u8; 9]; 6] = [
    [0xCD, 0x07, 0xAA, 0x5A, 0xCC, 0x80, 0x51, 0x01, 0x02],
    [0xCD, 0x07, 0xAA, 0x5A, 0xCC, 0x41, 0x91, 0x01, 0x03],
    [0xCD, 0x07, 0xAA, 0x5A, 0xCC, 0x00, 0x53, 0x01, 0x04],
    [0xCD, 0x07, 0xAA, 0x5A, 0xCC, 0xC1, 0x93, 0x01, 0x05],
    [0xCD, 0x07, 0xAA, 0x5A, 0xCC, 0x81, 0x92, 0x01, 0x06],
    [0xCD, 0x07, 0x5A, 0x5A, 0xCC, 0x40, 0x52, 0x01, 0x07],
];

const INIT: [u8; 3] = [0xC1, 0x00, 0x00];

fn pad64(data: &[u8]) -> [u8; 64] {
    let mut f = [0u8; 64];
    let n = data.len().min(64);
    f[..n].copy_from_slice(&data[..n]);
    f
}

fn sub(channel: u8) -> [u8; 25] {
    let data = [
        0xFE, 0x05, 0x07, 0x04, 0x06, 0x24, 0x1B, 0x22, 0x2C, 0x1C, 0x2D, 0x26, 0x27, 0x1F, 0x2E,
    ];
    let mut f = [0u8; 25];
    f[0] = 0xCD;
    f[1] = 0xEE;
    f[2] = 0x80;
    f[3] = 0x00;
    f[4] = 0x13;
    f[5] = 0x00;
    f[6] = 0xFF;
    f[7] = channel;
    f[8] = 0x0F;
    f[9..24].copy_from_slice(&data);
    f[24] = 0xAA;
    f
}

fn level_of(r: &[u8]) -> Option<i32> {
    if r.len() >= 12 && r[0] == 0xCE && r[8] == 0x04 && r[9] == 0x07 && r[10] <= 100 {
        Some(i32::from(r[10]))
    } else {
        None
    }
}

/// Sends an output report over the control pipe (HidD_SetOutputReport). data[0] is the report id.
fn set_output_report(path: &str, data: &[u8]) -> bool {
    let handle = unsafe {
        CreateFileW(
            &HSTRING::from(path),
            GENERIC_READ.0 | GENERIC_WRITE.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    };
    let Ok(handle) = handle else { return false };
    if handle.is_invalid() {
        return false;
    }
    let ok = unsafe { HidD_SetOutputReport(handle, data.as_ptr() as *const c_void, data.len() as u32) };
    unsafe {
        let _ = CloseHandle(handle);
    }
    ok.as_bool()
}

fn base() -> DeviceStatus {
    DeviceStatus {
        key: "dailing-g3".into(),
        name: "DaiLing G3".into(),
        kind: DeviceKind::Headset,
        via: "2.4 GHz receiver".into(),
        hw: Some((VID, PID)),
        grace_sec: 1800,
        ..Default::default()
    }
}

fn offline() -> DeviceStatus {
    DeviceStatus { connected: false, ..base() }
}

pub fn poll(ctx: &mut PollContext) {
    if ctx.is_claimed(VID, PID) {
        return;
    }

    let c3 = ctx.find(VID, PID, |c| c.path.to_lowercase().contains("col03")).into_iter().next();
    let c4 = ctx.find(VID, PID, |c| c.path.to_lowercase().contains("col04")).into_iter().next();
    let (Some(c3), Some(c4)) = (c3, c4) else {
        return;
    };

    // The 3-byte init on Col04 must go first; the handshake on Col03 is only accepted after it.
    let _ = set_output_report(&c4.path, &INIT);

    for step in HANDSHAKE {
        let _ = set_output_report(&c3.path, &pad64(&step));
        sleep_ms(40);
    }
    sleep_ms(60);
    let _ = set_output_report(&c3.path, &pad64(&sub(0x07)));
    sleep_ms(40);
    let _ = set_output_report(&c3.path, &pad64(&sub(0x08)));
    sleep_ms(40);

    // The receiver pushes the level right after the subscribe; unrelated frames are skipped.
    let percent = HidDev::open(&c3).and_then(|dev| dev.listen(2000, level_of));

    let status = match percent {
        Some(p) => DeviceStatus { percent: p, ..base() },
        None => offline(),
    };
    ctx.add(status, VID, PID);
}
