use std::{path::PathBuf, sync::mpsc};

use eframe::egui;

use super::{Desktop, history::Export, state::Attachment};

const MAX_IMAGE_BYTES: usize = 680 * 1024;
const MAX_IMAGES: usize = 4;

enum ResultData {
    Image(String, Attachment),
    Saved(PathBuf),
    Cancelled,
}

#[derive(Default)]
pub(super) struct NativeDialogs {
    pending: Option<mpsc::Receiver<Result<ResultData, String>>>,
}

impl NativeDialogs {
    fn start(
        &mut self,
        ctx: &egui::Context,
        operation: impl FnOnce() -> Result<ResultData, String> + Send + 'static,
    ) {
        if self.pending.is_some() {
            return;
        }
        let (send, receive) = mpsc::channel();
        self.pending = Some(receive);
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = send.send(operation());
            ctx.request_repaint();
        });
    }

    pub fn busy(&self) -> bool {
        self.pending.is_some()
    }
}

impl Desktop {
    pub(super) fn attach_image(&mut self, ctx: &egui::Context, session: String, clipboard: bool) {
        let initial = self.dialog_directory();
        let owner = picker::owner();
        self.native.start(ctx, move || {
            use base64::Engine as _;
            let (name, bytes) = if clipboard {
                ("Clipboard image".into(), clipboard_png()?)
            } else {
                let Some(path) = picker::choose(owner, initial.as_deref(), None)? else {
                    return Ok(ResultData::Cancelled);
                };
                use std::io::Read;
                let mut bytes = Vec::new();
                std::fs::File::open(&path)
                    .and_then(|file| {
                        file.take((MAX_IMAGE_BYTES + 1) as u64)
                            .read_to_end(&mut bytes)
                    })
                    .map_err(|error| format!("Reading image: {error}"))?;
                let name = path
                    .file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned();
                (name, bytes)
            };
            if bytes.len() > MAX_IMAGE_BYTES {
                return Err("Choose an image no larger than 680 KiB".into());
            }
            let mime = image_mime(&bytes).ok_or("Choose a PNG, JPEG, GIF, or WebP image")?;
            Ok(ResultData::Image(
                session,
                Attachment {
                    name,
                    data: base64::engine::general_purpose::STANDARD.encode(bytes),
                    mime: mime.into(),
                },
            ))
        });
    }

    pub(super) fn save_export(&mut self, export: Export) {
        let ctx = self.context.clone();
        if self.native.busy() {
            self.error = Some("Finish the open file dialog before exporting".into());
            return;
        }
        let initial = self.dialog_directory();
        let owner = picker::owner();
        self.native.start(&ctx, move || {
            let name = PathBuf::from(&export.filename);
            let name = name
                .file_name()
                .and_then(|value| value.to_str())
                .filter(|name| name.to_ascii_lowercase().ends_with(".html"))
                .unwrap_or("omp-session.html");
            let Some(path) = picker::choose(owner, initial.as_deref(), Some(name))? else {
                return Ok(ResultData::Cancelled);
            };
            // The chooser confirms overwrites. Commit the new contents only after fully writing them.
            let parent = path.parent().ok_or("Choose an absolute destination")?;
            let temp = parent.join(format!(".omp-export-{}.tmp", uuid::Uuid::new_v4()));
            let mut file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
                .map_err(|error| format!("Creating export: {error}"))?;
            use std::io::Write;
            let written = file
                .write_all(export.html.as_bytes())
                .and_then(|()| file.sync_all());
            drop(file);
            if let Err(error) = written.and_then(|()| std::fs::rename(&temp, &path)) {
                let _ = std::fs::remove_file(temp);
                return Err(format!("Saving export: {error}"));
            }
            Ok(ResultData::Saved(path))
        });
    }

    fn dialog_directory(&self) -> Option<PathBuf> {
        self.workspaces
            .iter()
            .find(|workspace| workspace.id == self.local.view.selected.workspace)
            .and_then(|workspace| {
                workspace
                    .roots
                    .iter()
                    .find(|root| root.id == self.local.view.selected.root)
            })
            .filter(|root| root.environment == "windows")
            .map(|root| PathBuf::from(&root.path))
            .or_else(super::state::data_dir)
    }

    pub(super) fn native_reply(&mut self) {
        let Some(pending) = &self.native.pending else {
            return;
        };
        let result = match pending.try_recv() {
            Ok(result) => result,
            Err(mpsc::TryRecvError::Empty) => return,
            Err(mpsc::TryRecvError::Disconnected) => Err("Windows dialog worker stopped".into()),
        };
        self.native.pending = None;
        match result {
            Ok(ResultData::Image(session, image)) => {
                let draft = self.local.drafts.entry(session).or_default();
                let size = draft
                    .images
                    .iter()
                    .chain([&image])
                    .map(|image| {
                        (image.data.len() / 4 * 3).saturating_sub(
                            image
                                .data
                                .bytes()
                                .rev()
                                .take_while(|byte| *byte == b'=')
                                .count(),
                        )
                    })
                    .sum::<usize>();
                if draft.images.len() >= MAX_IMAGES || size > MAX_IMAGE_BYTES {
                    self.error = Some("Attach up to four images totaling at most 680 KiB".into());
                } else {
                    draft.images.push(image);
                    self.drafts_dirty = true;
                }
            }
            Ok(ResultData::Saved(path)) => self.export_saved = Some(path),
            Ok(ResultData::Cancelled) => {}
            Err(error) => self.error = Some(error),
        }
    }
}

pub(super) fn image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(b"\xff\xd8\xff") {
        Some("image/jpeg")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") {
        Some("image/webp")
    } else {
        None
    }
}

#[cfg(windows)]
fn clipboard_png() -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    use std::{os::windows::process::CommandExt, process::Command};
    let windows = std::env::var_os("WINDIR").ok_or("Windows directory is unavailable")?;
    let script = r"
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
$image = [System.Windows.Forms.Clipboard]::GetImage()
if ($null -eq $image) { exit 21 }
try {
    if ([long]$image.Width * $image.Height -gt 16000000) { exit 22 }
    $stream = [IO.MemoryStream]::new()
    try {
        $image.Save($stream, [Drawing.Imaging.ImageFormat]::Png)
        if ($stream.Length -gt [int]$env:OMP_GUI_IMAGE_LIMIT) { exit 22 }
        [Console]::Write([Convert]::ToBase64String($stream.ToArray()))
    } finally { $stream.Dispose() }
} finally { $image.Dispose() }
";
    let output =
        Command::new(PathBuf::from(windows).join("System32/WindowsPowerShell/v1.0/powershell.exe"))
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-Sta",
                "-Command",
                script,
            ])
            .env("OMP_GUI_IMAGE_LIMIT", MAX_IMAGE_BYTES.to_string())
            .creation_flags(0x0800_0000)
            .output()
            .map_err(|error| format!("Reading the Windows clipboard: {error}"))?;
    if !output.status.success() {
        return Err(match output.status.code() {
            Some(21) => "The clipboard has no image".into(),
            Some(22) => "Choose an image no larger than 680 KiB".into(),
            _ => "Windows could not read the clipboard image".into(),
        });
    }
    base64::engine::general_purpose::STANDARD
        .decode(output.stdout)
        .map_err(|_| "Windows returned invalid image data".into())
}

#[cfg(not(windows))]
fn clipboard_png() -> Result<Vec<u8>, String> {
    Err("Clipboard image attachment is available on Windows".into())
}

#[cfg(windows)]
mod picker {
    use std::{
        ffi::{OsStr, OsString, c_void},
        os::windows::ffi::{OsStrExt, OsStringExt},
        path::{Path, PathBuf},
        ptr,
    };
    use windows_sys::Win32::Foundation::HWND;

    #[cfg_attr(target_arch = "x86", repr(C, packed(1)))]
    #[cfg_attr(not(target_arch = "x86"), repr(C))]
    struct OpenFileName {
        size: u32,
        owner: HWND,
        instance: *mut c_void,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        default_extension: *const u16,
        custom_data: isize,
        hook: Option<unsafe extern "system" fn(HWND, u32, usize, isize) -> usize>,
        template_name: *const u16,
        reserved: *mut c_void,
        reserved_flags: u32,
        extra_flags: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(data: *mut OpenFileName) -> i32;
        fn GetSaveFileNameW(data: *mut OpenFileName) -> i32;
        fn CommDlgExtendedError() -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetActiveWindow() -> HWND;
    }

    pub fn owner() -> usize {
        // Called from eframe's UI thread before starting the modal worker.
        unsafe { GetActiveWindow() as usize }
    }

    fn wide(value: &OsStr) -> Vec<u16> {
        value.encode_wide().chain([0]).collect()
    }

    pub fn choose(
        owner: usize,
        initial: Option<&Path>,
        suggested: Option<&str>,
    ) -> Result<Option<PathBuf>, String> {
        const OFN_NOCHANGEDIR: u32 = 0x0000_0008;
        const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
        const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
        const OFN_EXPLORER: u32 = 0x0008_0000;
        const OFN_DONTADDTORECENT: u32 = 0x0200_0000;
        const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
        let save = suggested.is_some();
        let (caption, filter) = if save {
            ("Export OMP session", "HTML files (*.html)\0*.html\0")
        } else {
            (
                "Attach an image",
                "Images (*.png;*.jpg;*.jpeg;*.gif;*.webp)\0*.png;*.jpg;*.jpeg;*.gif;*.webp\0",
            )
        };
        let title = wide(OsStr::new(caption));
        let filter = wide(OsStr::new(filter));
        let extension = wide(OsStr::new("html"));
        let dir = initial.map(|dir| wide(dir.as_os_str()));
        let mut file = vec![0u16; 32768];
        if let Some(name) = suggested {
            let name = wide(OsStr::new(name));
            if name.len() < file.len() {
                file[..name.len()].copy_from_slice(&name);
            }
        }
        // Unused OPENFILENAMEW fields are nullable pointers, zero integers, or a nullable callback.
        let mut data: OpenFileName = unsafe { std::mem::zeroed() };
        data.size = std::mem::size_of::<OpenFileName>() as u32;
        data.owner = owner as HWND;
        data.title = title.as_ptr();
        data.filter = filter.as_ptr();
        data.filter_index = 1;
        data.initial_dir = dir.as_ref().map_or(ptr::null(), |dir| dir.as_ptr());
        data.file = file.as_mut_ptr();
        data.max_file = file.len() as u32;
        data.default_extension = if save {
            extension.as_ptr()
        } else {
            ptr::null()
        };
        data.flags = OFN_EXPLORER
            | OFN_DONTADDTORECENT
            | OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            };
        // The buffers are pinned in scope until the modal call returns.
        let selected = unsafe {
            if save {
                GetSaveFileNameW(&mut data)
            } else {
                GetOpenFileNameW(&mut data)
            }
        };
        if selected == 0 {
            let error = unsafe { CommDlgExtendedError() };
            return if error == 0 {
                Ok(None)
            } else {
                Err(format!("Windows file dialog failed ({error:#x})"))
            };
        }
        let length = file.iter().position(|&ch| ch == 0).unwrap_or(file.len());
        Ok(Some(PathBuf::from(OsString::from_wide(&file[..length]))))
    }
}

#[cfg(not(windows))]
mod picker {
    use std::path::{Path, PathBuf};

    pub fn owner() -> usize {
        0
    }

    pub fn choose(_: usize, _: Option<&Path>, _: Option<&str>) -> Result<Option<PathBuf>, String> {
        Err("The file picker is available on Windows".into())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct SystemAccessibility {
    pub contrast: Option<super::render::SystemContrast>,
    pub reduced_motion: bool,
}

pub(super) fn system_accessibility() -> SystemAccessibility {
    #[cfg(windows)]
    {
        use std::ffi::c_void;

        const SPI_GETHIGHCONTRAST: u32 = 0x0042;
        const SPI_GETCLIENTAREAANIMATION: u32 = 0x1042;
        const HCF_HIGHCONTRASTON: u32 = 1;
        const COLOR_WINDOW: i32 = 5;
        const COLOR_WINDOWTEXT: i32 = 8;
        const COLOR_HIGHLIGHT: i32 = 13;
        const COLOR_HOTLIGHT: i32 = 26;

        #[repr(C)]
        struct HighContrast {
            size: u32,
            flags: u32,
            scheme: *mut u16,
        }

        #[link(name = "user32")]
        unsafe extern "system" {
            fn SystemParametersInfoW(action: u32, size: u32, value: *mut c_void, flags: u32)
            -> i32;
            fn GetSysColor(index: i32) -> u32;
        }

        let mut high = HighContrast {
            size: std::mem::size_of::<HighContrast>() as u32,
            flags: 0,
            scheme: std::ptr::null_mut(),
        };
        let mut animations = 1i32;
        // Both SPI actions read into these output buffers. Neither writes to Windows settings.
        let read_high = unsafe {
            SystemParametersInfoW(SPI_GETHIGHCONTRAST, high.size, (&raw mut high).cast(), 0)
        };
        let read_motion = unsafe {
            SystemParametersInfoW(
                SPI_GETCLIENTAREAANIMATION,
                0,
                (&raw mut animations).cast(),
                0,
            )
        };
        let color = |index| {
            let [red, green, blue, _] = unsafe { GetSysColor(index) }.to_le_bytes();
            eframe::egui::Color32::from_rgb(red, green, blue)
        };
        SystemAccessibility {
            contrast: (read_high != 0 && high.flags & HCF_HIGHCONTRASTON != 0).then(|| {
                super::render::SystemContrast {
                    background: color(COLOR_WINDOW),
                    foreground: color(COLOR_WINDOWTEXT),
                    link: color(COLOR_HOTLIGHT),
                    highlight: color(COLOR_HIGHLIGHT),
                }
            }),
            reduced_motion: read_motion != 0 && animations == 0,
        }
    }

    #[cfg(not(windows))]
    {
        SystemAccessibility::default()
    }
}
