//! macOS output-device handling.
//!
//! Why this exists rather than one call to cpal:
//!
//! cpal asks every device for its stream configuration and only lists the ones
//! that answer. macOS answers for a device only while the system routes audio to
//! it: a connected Bluetooth headset returns "invalid property value" until it is
//! the active output, so `HostTrait::output_devices()` hides exactly the device
//! the operator is trying to pick (measured here: Enco Buds absent from the list,
//! present the moment it became the default).
//!
//! CoreAudio reports the channel count of every device whether or not it is
//! active, so the list is built here. Opening follows the same rule: the chosen
//! device is made the system output, which activates it, and cpal then opens the
//! default device without further help.

use coreaudio::sys::*;
use std::ffi::{c_char, CStr};
use std::mem;
use std::ptr::null;

fn device_ids() -> Vec<AudioDeviceID> {
    unsafe {
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioHardwarePropertyDevices,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMaster,
        };
        let mut size = 0u32;
        if AudioObjectGetPropertyDataSize(kAudioObjectSystemObject, &addr, 0, null(), &mut size) != 0 {
            return Vec::new();
        }
        let n = size as usize / mem::size_of::<AudioDeviceID>();
        let mut ids: Vec<AudioDeviceID> = vec![0; n];
        if AudioObjectGetPropertyData(
            kAudioObjectSystemObject, &addr, 0, null(), &mut size,
            ids.as_mut_ptr() as *mut _,
        ) != 0 {
            return Vec::new();
        }
        ids
    }
}

fn name_of(id: AudioDeviceID) -> Option<String> {
    unsafe {
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyDeviceNameCFString,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMaster,
        };
        let mut cf: CFStringRef = null();
        let mut size = mem::size_of::<CFStringRef>() as u32;
        if AudioObjectGetPropertyData(id, &addr, 0, null(), &mut size,
                                      &mut cf as *mut _ as *mut _) != 0 || cf.is_null() {
            return None;
        }
        let mut buf = [0i8; 512];
        if CFStringGetCString(cf, buf.as_mut_ptr(), buf.len() as i64, kCFStringEncodingUTF8) == 0 {
            return None;
        }
        Some(CStr::from_ptr(buf.as_ptr() as *const c_char).to_string_lossy().into_owned())
    }
}

/// Channels the device can output. Non-zero even when macOS is routing elsewhere.
fn output_channels(id: AudioDeviceID) -> u32 {
    unsafe {
        let addr = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyStreamConfiguration,
            mScope: kAudioObjectPropertyScopeOutput,
            mElement: kAudioObjectPropertyElementMaster,
        };
        let mut size = 0u32;
        if AudioObjectGetPropertyDataSize(id, &addr, 0, null(), &mut size) != 0 || size == 0 {
            return 0;
        }
        let mut buf: Vec<u8> = vec![0; size as usize];
        if AudioObjectGetPropertyData(id, &addr, 0, null(), &mut size,
                                      buf.as_mut_ptr() as *mut _) != 0 {
            return 0;
        }
        let list = buf.as_ptr() as *const AudioBufferList;
        let n = (*list).mNumberBuffers as usize;
        let buffers = std::slice::from_raw_parts((*list).mBuffers.as_ptr(), n);
        buffers.iter().map(|b| b.mNumberChannels).sum()
    }
}

/// Every device that can play audio, by name, in CoreAudio's order.
///
/// An input and an output entry can share a name (a Bluetooth headset has both);
/// only the output-capable one is kept, and the list is deduplicated so the menu
/// does not show the same name twice.
pub fn output_names() -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for id in device_ids() {
        if output_channels(id) == 0 {
            continue;
        }
        if let Some(name) = name_of(id) {
            if !out.iter().any(|n| n == &name) { out.push(name); }
        }
    }
    out
}

/// Select the computer microphone even when the system default is a USB input.
pub fn built_in_input_name() -> Option<String> {
    device_ids().into_iter().find_map(|id| unsafe {
        let transport = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyTransportType,
            mScope: kAudioObjectPropertyScopeGlobal,
            mElement: kAudioObjectPropertyElementMaster,
        };
        let mut kind = 0_u32;
        let mut size = mem::size_of::<u32>() as u32;
        if AudioObjectGetPropertyData(id, &transport, 0, null(), &mut size, &mut kind as *mut _ as *mut _) != 0
            || kind != kAudioDeviceTransportTypeBuiltIn { return None; }
        let input = AudioObjectPropertyAddress {
            mSelector: kAudioDevicePropertyStreams,
            mScope: kAudioDevicePropertyScopeInput,
            mElement: kAudioObjectPropertyElementMaster,
        };
        size = 0;
        if AudioObjectGetPropertyDataSize(id, &input, 0, null(), &mut size) != 0 || size == 0 { return None; }
        name_of(id)
    })
}

/// Route system output to the named device, which is what activates it on macOS.
pub fn set_default_output(name: &str) -> Result<(), String> {
    let id = device_ids().into_iter()
        .find(|id| output_channels(*id) > 0 && name_of(*id).as_deref() == Some(name))
        .ok_or_else(|| format!("không thấy thiết bị “{name}” (đã ngắt kết nối?)"))?;
    unsafe {
        for selector in [
            kAudioHardwarePropertyDefaultOutputDevice,
            kAudioHardwarePropertyDefaultSystemOutputDevice,
        ] {
            let addr = AudioObjectPropertyAddress {
                mSelector: selector,
                mScope: kAudioObjectPropertyScopeGlobal,
                mElement: kAudioObjectPropertyElementMaster,
            };
            let status = AudioObjectSetPropertyData(
                kAudioObjectSystemObject, &addr, 0, null(),
                mem::size_of::<AudioDeviceID>() as u32,
                &id as *const _ as *const _,
            );
            if status != 0 {
                return Err(format!("CoreAudio từ chối đặt ngõ ra (mã {status})"));
            }
        }
    }
    Ok(())
}
