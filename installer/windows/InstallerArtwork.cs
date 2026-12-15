using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.IO;

internal static class InstallerArtwork
{
    private static void Main(string[] args)
    {
        using (var mark = new Bitmap(args[0]))
        {
            WriteIcon(mark);
            using (var header = new Bitmap(150, 57, PixelFormat.Format24bppRgb))
            using (Graphics canvas = Graphics.FromImage(header))
            {
                canvas.Clear(Color.White);
                DrawMark(canvas, mark, new Rectangle(91, 3, 51, 51));
                header.Save("rustriva-header.bmp", ImageFormat.Bmp);
            }
        }
    }

    private static void DrawMark(Graphics canvas, Bitmap mark, Rectangle bounds)
    {
        canvas.InterpolationMode = InterpolationMode.HighQualityBicubic;
        canvas.PixelOffsetMode = PixelOffsetMode.HighQuality;
        canvas.DrawImage(mark, bounds, 0, 0, mark.Width, mark.Height, GraphicsUnit.Pixel);
    }

    private static void WriteIcon(Bitmap mark)
    {
        int[] sizes = { 16, 20, 24, 32, 48, 64, 128, 256 };
        var frames = new List<byte[]>();
        foreach (int size in sizes)
        {
            using (var frame = new Bitmap(size, size, PixelFormat.Format32bppArgb))
            using (Graphics canvas = Graphics.FromImage(frame))
            using (var image = new MemoryStream())
            {
                canvas.Clear(Color.Transparent);
                DrawMark(canvas, mark, new Rectangle(0, 0, size, size));
                frame.Save(image, ImageFormat.Png);
                frames.Add(image.ToArray());
            }
        }
        using (var icon = new BinaryWriter(File.Create("rustriva.ico")))
        {
            icon.Write((ushort)0);
            icon.Write((ushort)1);
            icon.Write((ushort)sizes.Length);
            int offset = 6 + 16 * sizes.Length;
            for (int i = 0; i < sizes.Length; i++)
            {
                icon.Write((byte)(sizes[i] % 256));
                icon.Write((byte)(sizes[i] % 256));
                icon.Write((byte)0);
                icon.Write((byte)0);
                icon.Write((ushort)1);
                icon.Write((ushort)32);
                icon.Write(frames[i].Length);
                icon.Write(offset);
                offset += frames[i].Length;
            }
            foreach (byte[] frame in frames)
                icon.Write(frame);
        }
    }
}
