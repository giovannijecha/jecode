//! Native image boundary: reading an image from the system clipboard on an
//! explicit request, and converting images providers cannot take directly.
//!
//! Windows uses a bundled System.Windows.Forms and System.Drawing helper.
//! WSL tries Windows PowerShell through interop before falling back to Linux.
//! Native Linux uses an embedded helper that speaks
//! X11 or Wayland data-control and loads the desktop's imaging library.
//! Image bytes travel through stdin and stdout, never through arguments.

use crate::cancel::Cancellation;
use crate::process;
use std::process::Command;
use std::time::Duration;

const OUTPUT_LIMIT: usize = 96 * 1024 * 1024;

/// Reads the clipboard image as PNG bytes.
pub fn clipboard_image(cancellation: &Cancellation) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        let mut command = windows_command("clipboard")?;
        run(&mut command, None, Duration::from_secs(20), cancellation)
    }
    #[cfg(target_os = "linux")]
    {
        if super::paths::wsl() {
            let mut command = powershell(POWERSHELL_CLIPBOARD);
            if let Ok(stdout) = run(&mut command, None, Duration::from_secs(20), cancellation) {
                return crate::base64::decode(std::str::from_utf8(&stdout).unwrap_or("!"));
            }
            if cancellation.requested() {
                return Err("Operation cancelled".into());
            }
        }
        let mut command = linux_command("clipboard")?;
        run(&mut command, None, Duration::from_secs(20), cancellation)
    }
}

/// Produces a provider-ready image at most 2048 pixels on its long side: PNG,
/// or quality-85 JPEG when the PNG exceeds 512 KiB and the JPEG is smaller.
/// Applies embedded orientation when the platform decoder exposes it.
/// Returns the file extension and the bytes.
pub fn convert(
    data: &[u8],
    cancellation: &Cancellation,
) -> Result<(&'static str, Vec<u8>), String> {
    #[cfg(windows)]
    {
        let mut command = windows_command("convert")?;
        binary_converted(run(
            &mut command,
            Some(data.to_vec()),
            Duration::from_secs(60),
            cancellation,
        )?)
    }
    #[cfg(target_os = "linux")]
    {
        if super::paths::wsl() {
            let mut command = powershell(POWERSHELL_CONVERT);
            if let Ok(stdout) = run(
                &mut command,
                Some(data.to_vec()),
                Duration::from_secs(60),
                cancellation,
            ) {
                return windows_converted(stdout);
            }
            if cancellation.requested() {
                return Err("Operation cancelled".into());
            }
        }
        let mut command = linux_command("convert")?;
        binary_converted(run(
            &mut command,
            Some(data.to_vec()),
            Duration::from_secs(60),
            cancellation,
        )?)
    }
}

fn run(
    command: &mut Command,
    input: Option<Vec<u8>>,
    timeout: Duration,
    cancellation: &Cancellation,
) -> Result<Vec<u8>, String> {
    let program = command.get_program().to_string_lossy().into_owned();
    let output = process::run_observed(
        command,
        input,
        timeout,
        OUTPUT_LIMIT,
        cancellation,
        None,
        &mut |_| Ok(()),
    )
    .map_err(|error| format!("{program} could not run: {error}"))?;
    if output.cancelled {
        return Err("Operation cancelled".into());
    }
    if output.timed_out {
        return Err(format!("{program} timed out"));
    }
    if output.stdout_truncated {
        return Err("The image is too large".into());
    }
    match output.exit_code {
        Some(0) => {
            if let Some(error) = output.input_error {
                Err(format!("{program} could not run: {error}"))
            } else {
                Ok(output.stdout)
            }
        }
        Some(3) => Err("The clipboard has no image".into()),
        #[cfg(target_os = "linux")]
        Some(4) => {
            Err("Desktop clipboard access is unavailable or denied by the compositor".into())
        }
        #[cfg(target_os = "linux")]
        Some(6) => Err("The desktop image library is unavailable".into()),
        _ => Err(format!("{program} failed")),
    }
}

#[cfg(target_os = "linux")]
const POWERSHELL_CLIPBOARD: &str = r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
$data = [System.Windows.Forms.Clipboard]::GetDataObject()
$bytes = $null
if ($null -ne $data -and $data.GetDataPresent('PNG')) {
  $stream = $data.GetData('PNG')
  if ($stream -is [System.IO.Stream]) {
    $memory = New-Object System.IO.MemoryStream
    $stream.CopyTo($memory)
    $bytes = $memory.ToArray()
  }
}
if ($null -eq $bytes -and [System.Windows.Forms.Clipboard]::ContainsImage()) {
  $image = [System.Windows.Forms.Clipboard]::GetImage()
  $memory = New-Object System.IO.MemoryStream
  $image.Save($memory, [System.Drawing.Imaging.ImageFormat]::Png)
  $bytes = $memory.ToArray()
}
if ($null -eq $bytes) { exit 3 }
[Console]::Out.Write([Convert]::ToBase64String($bytes))"#;

#[cfg(target_os = "linux")]
const POWERSHELL_CONVERT: &str = r#"$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
$buffer = New-Object System.IO.MemoryStream
[Console]::OpenStandardInput().CopyTo($buffer)
$buffer.Position = 0
$source = [System.Drawing.Image]::FromStream($buffer)
if ($source.PropertyIdList -contains 0x0112) {
  $tag = $source.GetPropertyItem(0x0112)
  if ($tag.Type -eq 3 -and $tag.Value.Length -eq 2) {
    $orientation = [BitConverter]::ToUInt16($tag.Value, 0)
    if ($orientation -ge 2 -and $orientation -le 8) {
      $transform = @('RotateNoneFlipX', 'Rotate180FlipNone', 'Rotate180FlipX',
        'Rotate90FlipX', 'Rotate90FlipNone', 'Rotate270FlipX', 'Rotate270FlipNone')[$orientation - 2]
      $source.RotateFlip([System.Drawing.RotateFlipType]$transform)
    }
  }
}
$scale = [Math]::Min(1.0, 2048.0 / [Math]::Max($source.Width, $source.Height))
$width = [Math]::Max(1, [int]($source.Width * $scale))
$height = [Math]::Max(1, [int]($source.Height * $scale))
$bitmap = New-Object System.Drawing.Bitmap $width, $height
$graphics = [System.Drawing.Graphics]::FromImage($bitmap)
$graphics.InterpolationMode = 'HighQualityBicubic'
$graphics.PixelOffsetMode = 'HighQuality'
$graphics.DrawImage($source, 0, 0, $width, $height)
$graphics.Dispose()
$output = New-Object System.IO.MemoryStream
$bitmap.Save($output, [System.Drawing.Imaging.ImageFormat]::Png)
$extension = 'png'
if ($output.Length -gt 524288) {
  # Transparent areas become white, as image viewers show them.
  $flat = New-Object System.Drawing.Bitmap $width, $height, ([System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
  $canvas = [System.Drawing.Graphics]::FromImage($flat)
  $canvas.Clear([System.Drawing.Color]::White)
  $canvas.DrawImage($bitmap, 0, 0, $width, $height)
  $canvas.Dispose()
  $codec = [System.Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | Where-Object { $_.MimeType -eq 'image/jpeg' }
  $parameters = New-Object System.Drawing.Imaging.EncoderParameters 1
  $parameters.Param[0] = New-Object System.Drawing.Imaging.EncoderParameter ([System.Drawing.Imaging.Encoder]::Quality), 85L
  $jpeg = New-Object System.IO.MemoryStream
  $flat.Save($jpeg, $codec, $parameters)
  if ($jpeg.Length -lt $output.Length) {
    $output = $jpeg
    $extension = 'jpg'
  }
}
[Console]::Out.Write($extension + "`n" + [Convert]::ToBase64String($output.ToArray()))"#;

#[cfg(target_os = "linux")]
fn powershell(script: &str) -> Command {
    let mut command = crate::native::powershell();
    command.args([
        "-NoLogo",
        "-NoProfile",
        "-NonInteractive",
        "-Sta",
        "-Command",
        script,
    ]);
    command
}

#[cfg(any(target_os = "linux", test))]
fn windows_converted(stdout: Vec<u8>) -> Result<(&'static str, Vec<u8>), String> {
    let text = String::from_utf8(stdout).map_err(|_| "Image conversion failed")?;
    let (extension, data) = text.split_once('\n').ok_or("Image conversion failed")?;
    let extension = match extension.trim() {
        "png" => "png",
        "jpg" => "jpg",
        _ => return Err("Image conversion failed".into()),
    };
    Ok((extension, crate::base64::decode(data)?))
}

fn binary_converted(stdout: Vec<u8>) -> Result<(&'static str, Vec<u8>), String> {
    let (kind, bytes) = stdout.split_at(stdout.len().min(4));
    let extension = match kind {
        b"png\n" => "png",
        b"jpg\n" => "jpg",
        _ => return Err("Image conversion failed".into()),
    };
    if bytes.is_empty() {
        return Err("Image conversion failed".into());
    }
    Ok((extension, bytes.to_vec()))
}

#[cfg(windows)]
fn windows_command(action: &str) -> Result<Command, String> {
    let mut command = Command::new(crate::native::helper("clipboard_windows")?);
    command.arg(action);
    Ok(command)
}

#[cfg(target_os = "linux")]
fn linux_command(action: &str) -> Result<Command, String> {
    let mut command = Command::new(crate::native::helper("clipboard_linux")?);
    command.arg(action);
    Ok(command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_native_output_formats() {
        assert_eq!(
            windows_converted(b"jpg\n/9j/".to_vec()).unwrap(),
            ("jpg", vec![0xff, 0xd8, 0xff])
        );
        assert!(windows_converted(b"exe\nAAAA".to_vec()).is_err());
        assert_eq!(
            binary_converted(b"png\n\x89PNG".to_vec()).unwrap(),
            ("png", b"\x89PNG".to_vec())
        );
        assert!(binary_converted(b"png\n".to_vec()).is_err());
        assert!(binary_converted(b"other\nimage".to_vec()).is_err());
    }

    /// An uncompressed 24-bit BMP, a format providers do not take directly.
    fn bmp(width: u32, height: u32) -> Vec<u8> {
        let row = (width * 3).div_ceil(4) * 4;
        let size = 54 + row * height;
        let mut bytes = b"BM".to_vec();
        for value in [size, 0, 54, 40, width, height] {
            bytes.extend(value.to_le_bytes());
        }
        bytes.extend(1u16.to_le_bytes());
        bytes.extend(24u16.to_le_bytes());
        bytes.extend([0; 24]);
        bytes.resize(size as usize, 0x7f);
        bytes
    }

    #[test]
    #[ignore = "runs the native image converter on the host"]
    fn native_conversion_bounds_unsupported_images() {
        let (extension, png) = convert(&bmp(3000, 10), &Cancellation::default()).unwrap();
        assert_eq!(extension, "png");
        let detected = crate::attachments::media::detect(&png, "x", true);
        assert_eq!(
            (detected.media.as_str(), detected.width),
            ("image/png", Some(2048))
        );
        // Native converters can truncate or round the short side by one pixel.
        assert!(matches!(detected.height, Some(6 | 7)));
        let root = crate::test_support::Directory::new();
        let pool = crate::attachments::Pool::new(root.path().to_path_buf());
        let attachment = pool.import_bytes("scan.bmp", &bmp(5, 4)).unwrap();
        assert_eq!(attachment.media, "image/bmp");
        let (media, view) = pool.view(&attachment).unwrap().unwrap();
        assert_eq!(media, "image/png");
        assert_eq!(
            crate::attachments::media::detect(&view, "x", true).width,
            Some(5)
        );
        assert!(convert(b"not an image", &Cancellation::default()).is_err());
        // Detailed large images become a compact JPEG with the same geometry.
        let mut noise = bmp(3000, 1500);
        let mut state = 0x2545_f491_u32;
        for byte in &mut noise[54..] {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        let (extension, jpeg) = convert(&noise, &Cancellation::default()).unwrap();
        assert_eq!(extension, "jpg");
        let detected = crate::attachments::media::detect(&jpeg, "x", true);
        assert_eq!(
            (detected.media.as_str(), detected.width, detected.height),
            ("image/jpeg", Some(2048), Some(1024))
        );
    }

    #[test]
    #[ignore = "runs the native image converter on the host"]
    fn native_jpeg_view_applies_exif_orientation_without_changing_original() {
        // 48×32 JPEG of red, green, blue and yellow rectangles, drawn with System.Drawing.
        let jpeg = crate::base64::decode(concat!(
            "/9j/4AAQSkZJRgABAQEAYABgAAD/2wBDAAMCAgMCAgMDAwMEAwMEBQgFBQQEBQoHBwYIDAoMDAsKCwsNDhIQDQ4R",
            "DgsLEBYQERMUFRUVDA8XGBYUGBIUFRT/2wBDAQMEBAUEBQkFBQkUDQsNFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQU",
            "FBQUFBQUFBQUFBQUFBQUFBQUFBQUFBQUFBT/wAARCAAgADADASIAAhEBAxEB/8QAHwAAAQUBAQEBAQEAAAAAAAAA",
            "AAECAwQFBgcICQoL/8QAtRAAAgEDAwIEAwUFBAQAAAF9AQIDAAQRBRIhMUEGE1FhByJxFDKBkaEII0KxwRVS0fAk",
            "M2JyggkKFhcYGRolJicoKSo0NTY3ODk6Q0RFRkdISUpTVFVWV1hZWmNkZWZnaGlqc3R1dnd4eXqDhIWGh4iJipKT",
            "lJWWl5iZmqKjpKWmp6ipqrKztLW2t7i5usLDxMXGx8jJytLT1NXW19jZ2uHi4+Tl5ufo6erx8vP09fb3+Pn6/8QA",
            "HwEAAwEBAQEBAQEBAQAAAAAAAAECAwQFBgcICQoL/8QAtREAAgECBAQDBAcFBAQAAQJ3AAECAxEEBSExBhJBUQdh",
            "cRMiMoEIFEKRobHBCSMzUvAVYnLRChYkNOEl8RcYGRomJygpKjU2Nzg5OkNERUZHSElKU1RVVldYWVpjZGVmZ2hp",
            "anN0dXZ3eHl6goOEhYaHiImKkpOUlZaXmJmaoqOkpaanqKmqsrO0tba3uLm6wsPExcbHyMnK0tPU1dbX2Nna4uPk",
            "5ebn6Onq8vP09fb3+Pn6/9oADAMBAAIRAxEAPwD50ooor8MP9Uz7Gooor8SP+Y8KKKKAPy8ooor/AKMz+5T+g2ii",
            "iv8AlXP3AKKKKAP/2Q==",
        ))
        .unwrap();
        // An APP1 EXIF segment containing only Orientation=6 (90° clockwise).
        let exif = b"\xff\xe1\0\x22Exif\0\0II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x06\0\0\0\0\0\0\0";
        let mut original = [&jpeg[..2], exif, &jpeg[2..]].concat();
        // Keep the existing size-based view policy: a small JPEG stays direct.
        original.resize(512 * 1024 + 1, 0);
        let root = crate::test_support::Directory::new();
        let pool = crate::attachments::Pool::new(root.path().to_path_buf());
        let image = pool.import_bytes("rotate.jpg", &original).unwrap();
        let stored = pool.load(&image.id).unwrap();
        assert_eq!(std::fs::read(stored.path).unwrap(), original);
        assert_eq!((image.width, image.height), (Some(48), Some(32)));
        let (media, view) = pool.view(&image).unwrap().unwrap();
        assert_eq!(media, "image/png");
        let view = crate::attachments::media::detect(&view, "view", true);
        assert_eq!((view.width, view.height), (Some(32), Some(48)));
    }

    #[test]
    #[ignore = "runs the native image converter on the host"]
    fn native_imports_skip_unused_or_too_large_views() {
        let (_, png) = convert(&bmp(3000, 10), &Cancellation::default()).unwrap();
        let root = crate::test_support::Directory::new();
        let pool = crate::attachments::Pool::new(root.path().to_path_buf());

        let mut large = png.clone();
        large.resize(16 * 1024 * 1024 + 1, 0);
        assert!(convert(&large, &Cancellation::default()).unwrap().1.len() < large.len());
        let image = pool.import_bytes("large.png", &large).unwrap();
        let stored = pool.load(&image.id).unwrap();
        assert_eq!(std::fs::read(stored.path).unwrap(), large);
        assert!(!root.path().join(format!("{}.view.png", image.id)).exists());
        assert!(!root.path().join(format!("{}.view.jpg", image.id)).exists());

        let mut page = png;
        page.resize(600_000, 0);
        assert!(convert(&page, &Cancellation::default()).unwrap().1.len() < page.len());
        let url = format!("data:image/png;base64,{}", crate::base64::encode(&page));
        let mut message = crate::json::Value::object([(
            "annotations",
            crate::json::Value::Array(vec![crate::json::Value::string(&url)]),
        )]);
        crate::backend::openrouter::annotations::store(&mut message, Some(&pool)).unwrap();
        let reference = message
            .get("annotations")
            .and_then(crate::json::Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("jecode_attachment"))
            .and_then(crate::json::Value::as_str)
            .unwrap();
        let id = reference.strip_prefix("attachment:").unwrap();
        assert_eq!(std::fs::read(pool.load(id).unwrap().path).unwrap(), page);
        assert!(!root.path().join(format!("{id}.view.png")).exists());
        assert!(!root.path().join(format!("{id}.view.jpg")).exists());
        crate::backend::openrouter::annotations::restore(&mut message, Some(&pool)).unwrap();
        assert_eq!(
            message
                .get("annotations")
                .and_then(crate::json::Value::as_array)
                .and_then(|items| items.first())
                .and_then(crate::json::Value::as_str),
            Some(url.as_str())
        );
    }

    #[test]
    #[ignore = "reads the real system clipboard; prints only the outcome"]
    fn native_clipboard_read_reports_its_outcome() {
        match clipboard_image(&Cancellation::default()) {
            Ok(bytes) => {
                let detected = crate::attachments::media::detect(&bytes, "x", true);
                assert_eq!(detected.media, "image/png");
                eprintln!("clipboard image: {} bytes", bytes.len());
            }
            Err(error) => {
                assert_eq!(error, "The clipboard has no image");
                eprintln!("clipboard: {error}");
            }
        }
    }
}
