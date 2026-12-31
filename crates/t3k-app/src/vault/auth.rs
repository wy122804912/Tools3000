//! Native broker only. The application never reads a Windows password.
use super::{LOCKED, Result};
use std::{
    ptr::{null, null_mut},
    sync::Mutex,
};
use windows::{
    Foundation::IAsyncOperation,
    Security::Credentials::UI::{
        UserConsentVerificationResult as Outcome, UserConsentVerifier as Verifier,
        UserConsentVerifierAvailability as Availability,
    },
    Win32::System::WinRT::{
        IUserConsentVerifierInterop, RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize,
    },
    core::{HSTRING, factory},
};
use windows_sys::{
    Win32::{
        Foundation::{CloseHandle, HANDLE, HWND},
        Security::{
            Authentication::Identity::{
                LSA_STRING, LsaConnectUntrusted, LsaDeregisterLogonProcess, LsaFreeReturnBuffer,
                LsaLogonUser, SECURITY_LOGON_TYPE,
            },
            Credentials::*,
            *,
        },
        System::{
            Com::CoTaskMemFree,
            RemoteDesktop::*,
            SystemInformation::GetTickCount64,
            Threading::{GetCurrentProcess, OpenProcessToken},
        },
        UI::WindowsAndMessaging::IsWindowVisible,
    },
    core::w,
};
use zeroize::Zeroize;

#[derive(Default)]
struct Lease {
    epoch: u64,
    until: u64,
}
static LEASE: Mutex<Lease> = Mutex::new(Lease { epoch: 0, until: 0 });
fn now() -> u64 {
    unsafe { GetTickCount64() }
}
pub(super) fn lock() {
    if let Ok(mut lease) = LEASE.lock() {
        lease.epoch = lease.epoch.wrapping_add(1);
        lease.until = 0;
    }
    super::clipboard::expire();
}
pub(super) fn require() -> Result<()> {
    if LEASE.lock().is_ok_and(|l| l.until > now()) {
        Ok(())
    } else {
        Err(LOCKED)
    }
}

fn is_rdp() -> bool {
    fn query<T: Copy>(kind: WTS_INFO_CLASS) -> Option<T> {
        let mut p = null_mut();
        let mut len = 0;
        unsafe {
            if WTSQuerySessionInformationW(
                WTS_CURRENT_SERVER_HANDLE,
                WTS_CURRENT_SESSION,
                kind,
                &mut p,
                &mut len,
            ) == 0
                || p.is_null()
            {
                return None;
            }
            let result = (len as usize >= size_of::<T>()).then(|| p.cast::<T>().read_unaligned());
            WTSFreeMemory(p.cast());
            result
        }
    }
    query::<u16>(WTSClientProtocolType) == Some(2)
        && query::<i32>(WTSConnectState) == Some(WTSActive)
}
fn current_user(other: HANDLE) -> bool {
    let mut current = null_mut();
    // TOKEN_USER and SECURITY_MAX_SID_SIZE, with pointer alignment on both supported architectures.
    let mut a = [0usize; 32];
    let mut b = [0usize; 32];
    let mut len = 0;
    unsafe {
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut current) == 0 {
            return false;
        }
        let ok = GetTokenInformation(
            current,
            TokenUser,
            a.as_mut_ptr().cast(),
            size_of_val(&a) as u32,
            &mut len,
        ) != 0
            && GetTokenInformation(
                other,
                TokenUser,
                b.as_mut_ptr().cast(),
                size_of_val(&b) as u32,
                &mut len,
            ) != 0
            && EqualSid(
                (*a.as_ptr().cast::<TOKEN_USER>()).User.Sid,
                (*b.as_ptr().cast::<TOKEN_USER>()).User.Sid,
            ) != 0;
        CloseHandle(current);
        ok
    }
}
// Pass the opaque secure-desktop provider response straight to Windows LSA, once.
// A returned response without a successful local SID check never unlocks anything.
fn rdp_account(owner: HWND) -> bool {
    if !is_rdp() || unsafe { IsWindowVisible(owner) } == 0 {
        return false;
    }
    let info = CREDUI_INFOW {
        cbSize: size_of::<CREDUI_INFOW>() as u32,
        hwndParent: owner,
        pszCaptionText: w!("Tools3000"),
        pszMessageText: w!("请验证本次远程桌面会话的当前 Windows 账户。"),
        ..Default::default()
    };
    let (mut package, mut length, mut buffer) = (0, 0, null_mut());
    unsafe {
        let status = CredUIPromptForWindowsCredentialsW(
            &info,
            0,
            &mut package,
            null(),
            0,
            &mut buffer,
            &mut length,
            null_mut(),
            CREDUIWIN_ENUMERATE_CURRENT_USER | CREDUIWIN_SECURE_PROMPT,
        );
        if buffer.is_null() {
            return false;
        }
        let mut source = TOKEN_SOURCE {
            SourceName: [84, 51, 75, 67, 108, 105, 112, 0],
            ..Default::default()
        };
        let mut lsa = null_mut();
        let mut ok = false;
        if status == 0
            && length > 0
            && is_rdp()
            && AllocateLocallyUniqueId(&mut source.SourceIdentifier) != 0
            && LsaConnectUntrusted(&mut lsa) == 0
        {
            let mut name = *b"Tools3000\0";
            let origin = LSA_STRING {
                Length: 9,
                MaximumLength: 10,
                Buffer: name.as_mut_ptr(),
            };
            let (mut profile, mut bytes, mut luid, mut token, mut quotas, mut sub) = (
                null_mut(),
                0,
                Default::default(),
                null_mut(),
                Default::default(),
                0,
            );
            let code = LsaLogonUser(
                lsa,
                &origin,
                SECURITY_LOGON_TYPE::Interactive,
                package,
                buffer,
                length,
                null(),
                &source,
                &mut profile,
                &mut bytes,
                &mut luid,
                &mut token,
                &mut quotas,
                &mut sub,
            );
            ok = code == 0 && !token.is_null() && current_user(token) && is_rdp();
            if !token.is_null() {
                CloseHandle(token);
            }
            if !profile.is_null() {
                LsaFreeReturnBuffer(profile);
            }
            LsaDeregisterLogonProcess(lsa);
        }
        std::slice::from_raw_parts_mut(buffer.cast::<u8>(), length as usize).zeroize();
        CoTaskMemFree(buffer);
        ok
    }
}
fn verify(owner: HWND) -> windows::core::Result<bool> {
    let state = Verifier::CheckAvailabilityAsync()?.join()?;
    if state == Availability::DeviceNotPresent {
        return Ok(rdp_account(owner));
    }
    if state != Availability::Available {
        return Ok(false);
    }
    let interop = factory::<Verifier, IUserConsentVerifierInterop>()?;
    let op: IAsyncOperation<Outcome> = unsafe {
        interop.RequestVerificationForWindowAsync(
            windows::Win32::Foundation::HWND(owner),
            &HSTRING::from("验证身份以使用 Tools3000 密码库"),
        )?
    };
    let outcome = op.join()?;
    Ok(
        outcome == Outcome::Verified
            || (outcome == Outcome::DeviceNotPresent && rdp_account(owner)),
    )
}
pub(super) fn authorize(owner: HWND, fresh: bool) -> Result<()> {
    if !fresh && require().is_ok() {
        return Ok(());
    }
    let epoch = LEASE.lock().map_err(|_| LOCKED)?.epoch;
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| LOCKED)?;
    let ok = verify(owner).unwrap_or(false);
    unsafe { RoUninitialize() };
    if !ok {
        return Err("验证取消或未通过。仅远程桌面无 Hello 设备时可使用当前 Windows 账户。");
    }
    let mut lease = LEASE.lock().map_err(|_| LOCKED)?;
    if epoch != lease.epoch {
        return Err(LOCKED);
    }
    lease.until = now().saturating_add(3_600_000);
    Ok(())
}
