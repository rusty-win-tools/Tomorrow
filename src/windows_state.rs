use crate::reminders::{Choice, Kind, folder_path, volume_id};
use anyhow::{Context, Result, bail, ensure};
use std::{
    collections::{BTreeMap, HashMap},
    fs::File,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows::{
    Win32::{
        Foundation::E_NOINTERFACE,
        Networking::NetworkListManager::{
            INetworkListManager, NLM_ENUM_NETWORK_CONNECTED, NetworkListManager,
        },
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED,
                CoCreateInstance, CoInitializeEx, CoUninitialize,
            },
            Variant::VARIANT,
        },
        UI::Shell::{Folder2, IShellFolderViewDual, IShellWindows, IWebBrowser2, ShellWindows},
    },
    core::Interface,
};
use windows_sys::Win32::{
    Devices::DeviceAndDriverInstallation::*,
    Foundation::{ERROR_DEVICE_NOT_CONNECTED, ERROR_NOT_READY},
    Storage::FileSystem::{
        BusTypeUsb, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDriveTypeW, GetLogicalDrives,
        GetVolumeNameForVolumeMountPointW,
    },
    System::{
        Diagnostics::Debug::MessageBeep,
        IO::DeviceIoControl,
        Ioctl::{
            IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
            STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
        },
        WindowsProgramming::{DRIVE_FIXED, DRIVE_REMOVABLE, DRIVE_UNKNOWN},
    },
    UI::WindowsAndMessaging::{
        FLASHW_TRAY, FLASHWINFO, FlashWindowEx, IsIconic, MB_ICONINFORMATION, SW_RESTORE,
        ShowWindowAsync,
    },
};

pub fn notify(hwnd: isize) {
    let window = hwnd as windows_sys::Win32::Foundation::HWND;
    unsafe {
        MessageBeep(MB_ICONINFORMATION);
        if window.is_null() {
            return;
        }
        if IsIconic(window) != 0 {
            ShowWindowAsync(window, SW_RESTORE);
        }
        FlashWindowEx(&FLASHWINFO {
            cbSize: size_of::<FLASHWINFO>() as u32,
            hwnd: window,
            dwFlags: FLASHW_TRAY,
            uCount: 4,
            dwTimeout: 0,
        });
    }
}

pub fn sample(kind: Kind, labels: &mut HashMap<String, String>) -> Result<Vec<Choice>> {
    let kind = kind.source();
    match kind {
        Kind::Device => return devices(labels),
        Kind::Backup => return drives(labels),
        _ => {}
    }
    // The shell and NLM proxies stay on the sampling thread and drop before uninitialization.
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
    }
    let result = if kind == Kind::Folder {
        explorer()
    } else {
        networks()
    };
    unsafe {
        CoUninitialize();
    }
    result
}

fn usb_storage(letter: char) -> Option<bool> {
    // Allow room for the variable tail some drivers require, but use only the bus type.
    #[repr(C)]
    struct Descriptor {
        device: STORAGE_DEVICE_DESCRIPTOR,
        _tail: [u8; 4096],
    }

    // Zero desired access allows descriptor queries, not reading the volume's contents.
    let volume = File::options()
        .access_mode(0)
        .share_mode(FILE_SHARE_READ | FILE_SHARE_WRITE)
        .open(format!(r"\\.\{letter}:"))
        .ok()?;
    let query = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        ..Default::default()
    };
    let mut descriptor = Descriptor {
        device: STORAGE_DEVICE_DESCRIPTOR::default(),
        _tail: [0; 4096],
    };
    let mut bytes = 0;
    let success = unsafe {
        DeviceIoControl(
            volume.as_raw_handle(),
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const query).cast(),
            size_of_val(&query) as u32,
            (&raw mut descriptor).cast(),
            size_of_val(&descriptor) as u32,
            &mut bytes,
            null_mut(),
        )
    };
    let required = std::mem::offset_of!(STORAGE_DEVICE_DESCRIPTOR, BusType)
        + size_of_val(&descriptor.device.BusType);
    (success != 0 && bytes as usize >= required).then_some(descriptor.device.BusType == BusTypeUsb)
}

fn mount_guid(path: &str) -> Result<String> {
    let guid = path
        .strip_prefix(r"\\?\Volume{")
        .and_then(|s| s.strip_suffix("}\\"))
        .filter(|value| volume_id(value))
        .context("Windows returned an invalid volume ID")?;
    Ok(guid.to_ascii_lowercase())
}

fn drives(labels: &mut HashMap<String, String>) -> Result<Vec<Choice>> {
    let mask = unsafe { GetLogicalDrives() };
    ensure!(mask != 0, "Cannot enumerate mounted drives");
    let mut current = HashMap::new();
    let mut external = Vec::new();
    for index in 0..26 {
        if mask & (1 << index) == 0 {
            continue;
        }
        let letter = char::from(b'A' + index);
        let root = [letter as u16, b':' as u16, b'\\' as u16, 0];
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        let tracked = labels.values().any(|v| v.starts_with(letter));
        ensure!(
            kind != DRIVE_UNKNOWN || !tracked,
            "Drive {letter}: is temporarily unavailable"
        );
        if !matches!(kind, DRIVE_REMOVABLE | DRIVE_FIXED) {
            continue;
        }
        let mut name = [0u16; 64];
        if unsafe {
            GetVolumeNameForVolumeMountPointW(root.as_ptr(), name.as_mut_ptr(), name.len() as u32)
        } == 0
        {
            let error = io::Error::last_os_error();
            if matches!(
                error.raw_os_error().map(|e| e as u32),
                Some(ERROR_NOT_READY | ERROR_DEVICE_NOT_CONNECTED)
            ) || (kind == DRIVE_FIXED && !tracked && usb_storage(letter) != Some(true))
            {
                continue;
            }
            return Err(error).context(format!("Cannot identify drive {letter}:"));
        }
        let end = name
            .iter()
            .position(|&v| v == 0)
            .context("Incomplete volume identity")?;
        let key = mount_guid(&String::from_utf16(&name[..end])?)?;
        if current.contains_key(&key) {
            continue;
        }
        // Cache the bus classification by GUID (never by reusable drive letter).
        if kind == DRIVE_FIXED {
            let usb = labels
                .get(&key)
                .map(|s| !s.is_empty())
                .or_else(|| usb_storage(letter));
            if usb == Some(false) {
                current.insert(key, String::new());
                continue;
            }
            if usb.is_none() {
                continue;
            }
        }
        let description = if kind == DRIVE_FIXED {
            "USB drive"
        } else {
            "Removable drive"
        };
        let name = format!(r"{letter}:\  ·  {description}");
        current.insert(key.clone(), name.clone());
        external.push(Choice { key, name });
    }
    ensure!(
        mask == unsafe { GetLogicalDrives() },
        "Mounted drives changed during the check"
    );
    *labels = current;
    Ok(external)
}

fn networks() -> Result<Vec<Choice>> {
    let mut connected = Vec::new();
    unsafe {
        let manager: INetworkListManager = CoCreateInstance(
            &NetworkListManager,
            None,
            CLSCTX_INPROC_SERVER | CLSCTX_LOCAL_SERVER,
        )?;
        let networks = manager.GetNetworks(NLM_ENUM_NETWORK_CONNECTED)?;
        loop {
            let mut current = [None];
            let mut received = 0;
            networks.Next(&mut current, Some(&mut received))?;
            if received == 0 {
                break;
            }
            let network = current[0].take().context("Missing network profile")?;
            connected.push(Choice {
                key: format!("{:?}", network.GetNetworkId()?),
                name: network.GetName()?.to_string(),
            });
        }
    }
    connected.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(connected)
}

fn explorer() -> Result<Vec<Choice>> {
    let mut paths = BTreeMap::new();
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let count = windows.Count()?;
        for index in 0..count {
            let window = windows.Item(&VARIANT::from(index))?;
            let browser = match window.cast::<IWebBrowser2>() {
                Ok(browser) => browser,
                Err(e) if e.code() == E_NOINTERFACE => continue,
                Err(e) => return Err(e.into()),
            };
            let view = match browser.Document()?.cast::<IShellFolderViewDual>() {
                Ok(view) => view,
                Err(e) if e.code() == E_NOINTERFACE => continue,
                Err(e) => return Err(e.into()),
            };
            let folder: Folder2 = view.Folder()?.cast()?;
            let path = folder.Self_()?.Path()?.to_string();
            if let Some(key) = folder_path(&path) {
                let name = Path::new(&key)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or(&key);
                paths.insert(
                    key.to_lowercase(),
                    Choice {
                        name: name.into(),
                        key,
                    },
                );
            }
        }
        ensure!(
            count == windows.Count()?,
            "Explorer windows changed during the check"
        );
    }
    Ok(paths.into_values().collect())
}

fn device_name(id: &[u16]) -> Option<String> {
    let mut device = 0;
    let mut text = [0u16; 512];
    unsafe {
        if CM_Locate_DevNodeW(&mut device, id.as_ptr(), CM_LOCATE_DEVNODE_NORMAL) != CR_SUCCESS {
            return None;
        }
        for property in [CM_DRP_FRIENDLYNAME, CM_DRP_DEVICEDESC] {
            let mut bytes = size_of_val(&text) as u32;
            if CM_Get_DevNode_Registry_PropertyW(
                device,
                property,
                null_mut(),
                text.as_mut_ptr().cast(),
                &mut bytes,
                0,
            ) == CR_SUCCESS
            {
                let name = String::from_utf16_lossy(&text[..text.iter().position(|v| *v == 0)?]);
                if !name.is_empty() {
                    return Some(name);
                }
            }
        }
    }
    None
}

fn present_ids() -> Result<Vec<u16>> {
    let flags = CM_GETIDLIST_FILTER_PRESENT;
    for _ in 0..3 {
        let mut len = 0;
        let code = unsafe { CM_Get_Device_ID_List_SizeW(&mut len, null(), flags) };
        ensure!(code == CR_SUCCESS, "Cannot size the device list ({code})");
        let mut list = vec![0; len as usize];
        let code = unsafe { CM_Get_Device_ID_ListW(null(), list.as_mut_ptr(), len, flags) };
        if code == CR_BUFFER_SMALL {
            continue;
        }
        ensure!(code == CR_SUCCESS, "Cannot enumerate devices ({code})");
        return Ok(list);
    }
    bail!("Devices changed during the check")
}

fn devices(labels: &mut HashMap<String, String>) -> Result<Vec<Choice>> {
    let list = present_ids()?;
    let mut present = Vec::new();
    let mut cache = HashMap::new();
    for id in list
        .split_inclusive(|v| *v == 0)
        .take_while(|v| v.len() > 1)
    {
        ensure!(id.last() == Some(&0), "Incomplete device list");
        let key = String::from_utf16(&id[..id.len() - 1])?;
        let name = labels
            .remove(&key)
            .or_else(|| device_name(id))
            .unwrap_or_else(|| key.clone());
        cache.insert(key.clone(), name.clone());
        present.push(Choice { key, name });
    }
    ensure!(
        !present.is_empty(),
        "Windows returned no device information"
    );
    *labels = cache;
    present.sort_by_cached_key(|v| {
        let external = ["USB", "HID", "BTH", "SWD\\WPDBUSENUM"]
            .iter()
            .any(|s| v.key.starts_with(s));
        (!external, v.name.to_lowercase())
    });
    Ok(present)
}
