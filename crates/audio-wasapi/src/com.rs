use anyhow::{Context, Result};
use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, HANDLE, RPC_E_CHANGED_MODE, WAIT_OBJECT_0};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    AvRevertMmThreadCharacteristics, AvSetMmThreadCharacteristicsW, CreateEventW,
    WaitForSingleObject,
};

/// RAII guard for COM initialization on the current thread.
pub struct ComGuard {
    should_uninit: bool,
}

impl ComGuard {
    pub fn init_mta() -> Result<Self> {
        let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        if hr.is_ok() {
            Ok(Self {
                should_uninit: true,
            })
        } else if hr == RPC_E_CHANGED_MODE {
            // Thread already initialized COM in STA mode (e.g., UI thread).
            Ok(Self {
                should_uninit: false,
            })
        } else {
            Err(anyhow::anyhow!("CoInitializeEx failed: {hr:?}"))
        }
    }
}

impl Drop for ComGuard {
    fn drop(&mut self) {
        if self.should_uninit {
            unsafe { CoUninitialize() };
        }
    }
}

/// RAII guard registering the current thread with Windows MMCSS ("Pro Audio")
/// for real-time audio scheduling priority.
pub struct MmcssGuard {
    handle: Option<HANDLE>,
}

impl MmcssGuard {
    pub fn enter_pro_audio() -> Self {
        let mut task_index = 0u32;
        let handle = unsafe { AvSetMmThreadCharacteristicsW(w!("Pro Audio"), &mut task_index) }.ok();
        if handle.is_none() {
            log::warn!("Failed to register thread with MMCSS Pro Audio");
        }
        Self { handle }
    }
}

impl Drop for MmcssGuard {
    fn drop(&mut self) {
        if let Some(h) = self.handle {
            let _ = unsafe { AvRevertMmThreadCharacteristics(h) };
        }
    }
}

/// RAII wrapper for a Win32 auto-reset Event handle.
pub struct EventHandle {
    handle: HANDLE,
}

impl EventHandle {
    pub fn new() -> Result<Self> {
        let handle = unsafe { CreateEventW(None, false, false, None) }
            .context("CreateEventW failed")?;
        Ok(Self { handle })
    }

    pub fn raw(&self) -> HANDLE {
        self.handle
    }

    /// Waits up to `timeout_ms` milliseconds. Returns `true` if signaled.
    pub fn wait(&self, timeout_ms: u32) -> bool {
        let res = unsafe { WaitForSingleObject(self.handle, timeout_ms) };
        res == WAIT_OBJECT_0
    }
}

impl Drop for EventHandle {
    fn drop(&mut self) {
        let _ = unsafe { CloseHandle(self.handle) };
    }
}
