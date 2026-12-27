// Owned Windows clipboard and image adapter, compiled at build time.
// Eliminates runtime powershell.exe startup for text copy, clipboard image
// capture, and image conversion. Data travels on stdin/stdout only.
using System;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;
using System.Runtime.InteropServices;
using System.Text;
using System.Threading;
using System.Windows.Forms;

public static class JecodeWindowsClipboard {
    const int MaxDimension = 2048;
    const long JpegThreshold = 524288;

    [STAThread]
    public static int Main(string[] args) {
        if (args.Length != 1) return 5;
        try {
            switch (args[0]) {
                case "copy":
                    return CopyText();
                case "clipboard":
                    return ReadClipboardImage();
                case "convert":
                    return ConvertImage();
                default:
                    return 5;
            }
        } catch {
            return 1;
        }
    }

    static int CopyText() {
        using (var reader = new StreamReader(Console.OpenStandardInput(), new UTF8Encoding(false, true), false)) {
            string text = reader.ReadToEnd();
            if (text.Length == 0) return 1;
            for (int attempt = 0; ; attempt++) {
                try {
                    Clipboard.SetText(text, TextDataFormat.UnicodeText);
                    return 0;
                } catch (ExternalException) {
                    if (attempt >= 5) throw;
                    Thread.Sleep(20);
                }
            }
        }
    }

    static int ReadClipboardImage() {
        byte[] bytes = null;
        IDataObject data = Clipboard.GetDataObject();
        if (data != null && data.GetDataPresent("PNG")) {
            using (var stream = data.GetData("PNG") as Stream) {
                if (stream != null) {
                    using (var memory = new MemoryStream()) {
                        stream.CopyTo(memory);
                        bytes = memory.ToArray();
                    }
                }
            }
        }
        if (bytes == null && Clipboard.ContainsImage()) {
            using (Image image = Clipboard.GetImage()) {
                if (image != null) {
                    using (var memory = new MemoryStream()) {
                        image.Save(memory, ImageFormat.Png);
                        bytes = memory.ToArray();
                    }
                }
            }
        }
        if (bytes == null || bytes.Length == 0) return 3;
        using (Stream output = Console.OpenStandardOutput()) {
            output.Write(bytes, 0, bytes.Length);
            output.Flush();
        }
        return 0;
    }

    static int ConvertImage() {
        using (var input = new MemoryStream()) {
            Console.OpenStandardInput().CopyTo(input);
            input.Position = 0;
            using (Image source = Image.FromStream(input)) {
                ApplyOrientation(source);
                double scale = Math.Min(1.0, (double)MaxDimension / Math.Max(source.Width, source.Height));
                int width = Math.Max(1, (int)(source.Width * scale));
                int height = Math.Max(1, (int)(source.Height * scale));
                using (var bitmap = new Bitmap(width, height)) {
                    using (var graphics = Graphics.FromImage(bitmap)) {
                        graphics.InterpolationMode = InterpolationMode.HighQualityBicubic;
                        graphics.PixelOffsetMode = PixelOffsetMode.HighQuality;
                        graphics.DrawImage(source, 0, 0, width, height);
                    }
                    byte[] payload;
                    string header = "png\n";
                    using (var png = new MemoryStream()) {
                        bitmap.Save(png, ImageFormat.Png);
                        payload = png.ToArray();
                    }
                    if (payload.Length > JpegThreshold) {
                        using (var flat = new Bitmap(width, height, PixelFormat.Format24bppRgb)) {
                            using (var canvas = Graphics.FromImage(flat)) {
                                canvas.Clear(Color.White);
                                canvas.DrawImage(bitmap, 0, 0, width, height);
                            }
                            ImageCodecInfo codec = FindJpegCodec();
                            if (codec != null) {
                                using (var parameters = new EncoderParameters(1))
                                using (var jpeg = new MemoryStream()) {
                                    parameters.Param[0] = new EncoderParameter(System.Drawing.Imaging.Encoder.Quality, 85L);
                                    flat.Save(jpeg, codec, parameters);
                                    if (jpeg.Length < payload.Length) {
                                        payload = jpeg.ToArray();
                                        header = "jpg\n";
                                    }
                                }
                            }
                        }
                    }
                    using (Stream output = Console.OpenStandardOutput()) {
                        byte[] prefix = Encoding.ASCII.GetBytes(header);
                        output.Write(prefix, 0, prefix.Length);
                        output.Write(payload, 0, payload.Length);
                        output.Flush();
                    }
                }
            }
        }
        return 0;
    }

    static void ApplyOrientation(Image source) {
        const int OrientationTag = 0x0112;
        if (Array.IndexOf(source.PropertyIdList, OrientationTag) < 0) return;
        PropertyItem tag = source.GetPropertyItem(OrientationTag);
        if (tag == null || tag.Type != 3 || tag.Value == null || tag.Value.Length != 2) return;
        RotateFlipType transform;
        switch (BitConverter.ToUInt16(tag.Value, 0)) {
            case 2: transform = RotateFlipType.RotateNoneFlipX; break;
            case 3: transform = RotateFlipType.Rotate180FlipNone; break;
            case 4: transform = RotateFlipType.Rotate180FlipX; break;
            case 5: transform = RotateFlipType.Rotate90FlipX; break;
            case 6: transform = RotateFlipType.Rotate90FlipNone; break;
            case 7: transform = RotateFlipType.Rotate270FlipX; break;
            case 8: transform = RotateFlipType.Rotate270FlipNone; break;
            default: return;
        }
        source.RotateFlip(transform);
    }

    static ImageCodecInfo FindJpegCodec() {
        foreach (ImageCodecInfo codec in ImageCodecInfo.GetImageEncoders()) {
            if (codec.MimeType == "image/jpeg") return codec;
        }
        return null;
    }
}
