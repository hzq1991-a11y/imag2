//! Shared opaque libjxl thread runner, independent of the pinned pixel ABI.
use super::{Destroy, symbol};
use imag2_core::{Error, ErrorKind, Result};
use libloading::Library;
use std::{
    ffi::{c_int, c_void},
    path::Path,
    ptr::{self, NonNull},
};

type ParallelInit = unsafe extern "C" fn(*mut c_void, usize) -> c_int;
type ParallelFunction = unsafe extern "C" fn(*mut c_void, u32, usize);
pub(super) type ParallelRunner = unsafe extern "C" fn(
    *mut c_void,
    *mut c_void,
    ParallelInit,
    ParallelFunction,
    u32,
    u32,
) -> c_int;
pub(super) type SetParallelRunner =
    unsafe extern "C" fn(*mut c_void, Option<ParallelRunner>, *mut c_void) -> c_int;
type CreateRunner = unsafe extern "C" fn(*const c_void, usize) -> *mut c_void;

pub(super) struct ThreadApi {
    create: CreateRunner,
    destroy: Destroy,
    pub(super) run: ParallelRunner,
    // Must outlive every copied runner symbol and every Runner guard.
    _library: Library,
}

impl ThreadApi {
    pub(super) fn load(main_path: &Path) -> Result<Self> {
        // A bare Unix soname is resolved by the system loader, rather than
        // relative to the process CWD. Match that policy for the runner. An
        // explicit path remains authoritative and uses only its sibling.
        #[cfg(unix)]
        let system_search = main_path.components().count() == 1;
        #[cfg(not(unix))]
        let system_search = false;
        let directory = if system_search {
            None
        } else {
            let absolute = std::fs::canonicalize(main_path).map_err(|error| {
                Error::coded(
                    ErrorKind::BackendUnavailable,
                    format!(
                        "cannot resolve libjxl path for its sibling thread runner {}: {error}",
                        main_path.display()
                    ),
                )
            })?;
            Some(
                absolute
                    .parent()
                    .ok_or_else(|| {
                        Error::coded(
                            ErrorKind::BackendUnavailable,
                            "libjxl path has no parent directory for its runner",
                        )
                    })?
                    .to_owned(),
            )
        };
        #[cfg(windows)]
        let names = ["jxl_threads.dll"];
        #[cfg(target_os = "linux")]
        let names = ["libjxl_threads.so.0.13", "libjxl_threads.so"];
        #[cfg(target_os = "macos")]
        let names = ["libjxl_threads.0.13.dylib", "libjxl_threads.dylib"];
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        let names = ["libjxl_threads.so"];
        let mut failures = Vec::new();
        for name in names {
            let path = directory
                .as_ref()
                .map_or_else(|| name.into(), |dir| dir.join(name));
            match super::open_library(&path) {
                Ok(library) => {
                    // SAFETY: signatures are from thread_parallel_runner.h;
                    // this struct owns the runner DLL for all guard lifetimes.
                    return unsafe {
                        Ok(Self {
                            create: symbol(&library, b"JxlThreadParallelRunnerCreate\0")?,
                            destroy: symbol(&library, b"JxlThreadParallelRunnerDestroy\0")?,
                            run: symbol(&library, b"JxlThreadParallelRunner\0")?,
                            _library: library,
                        })
                    };
                }
                Err(error) => failures.push(error.to_string()),
            }
        }
        Err(Error::coded(
            ErrorKind::BackendUnavailable,
            format!(
                "libjxl sibling thread runner is unavailable; no serial fallback: {}",
                failures.join("; ")
            ),
        ))
    }
}

pub(super) struct Runner<'a> {
    pub(super) pointer: NonNull<c_void>,
    api: &'a ThreadApi,
}

impl<'a> Runner<'a> {
    pub(super) fn new(api: &'a ThreadApi, threads: usize) -> Result<Self> {
        check_threads(threads)?;
        // With zero workers libjxl's runner executes on the calling thread.
        // Otherwise it runs exactly the requested number of workers and waits
        // on the calling thread (which does not execute range tasks).
        let workers = if threads == 1 { 0 } else { threads };
        let pointer =
            NonNull::new(unsafe { (api.create)(ptr::null(), workers) }).ok_or_else(|| {
                Error::coded(
                    ErrorKind::BudgetExceeded,
                    "libjxl thread runner allocation failed",
                )
            })?;
        Ok(Self { pointer, api })
    }
}

impl Drop for Runner<'_> {
    fn drop(&mut self) {
        // Native context must be declared after this guard and destroyed first.
        unsafe { (self.api.destroy)(self.pointer.as_ptr()) };
    }
}

pub(super) fn check_threads(threads: usize) -> Result<()> {
    if !(1..=64).contains(&threads) {
        Err(Error::Invalid(
            "JPEG XL backend threads must be 1..64".into(),
        ))
    } else {
        Ok(())
    }
}
