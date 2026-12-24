#!/usr/bin/env python3
"""Makes the sample files in this folder. Every picture is drawn here; none is a photo of anything.

The place in them is the Eiffel Tower, the person is "Sample Person" and the serial number is
"SN-TEST-0001", so a test can look for the exact words.

    pip install pillow pillow-heif reportlab
    python3 tests/samples/make.py

It also needs exiftool and ffmpeg. The files are committed, so the tests need none of this.
"""

import base64
import io
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

import pillow_heif
from PIL import Image, ImageCms, ImageDraw
from reportlab.pdfgen import canvas

HERE = Path(__file__).resolve().parent
TMP = Path(tempfile.mkdtemp(prefix="snitch-samples-"))
LAT, LON = "48.8584", "2.2945"
pillow_heif.register_heif_opener()


def run(*args):
    subprocess.run([str(a) for a in args], check=True, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)


def picture(w=64, h=48, shade=0):
    im = Image.new("RGB", (w, h))
    im.putdata([((x * 4 + shade) % 256, (y * 5) % 256, 140) for y in range(h) for x in range(w)])
    ImageDraw.Draw(im).ellipse((w // 4, h // 4, w // 2, h // 2), fill=(250, 200, 20))
    return im


def jpeg(w=64, h=48, shade=0, **more):
    out = io.BytesIO()
    picture(w, h, shade).save(out, "JPEG", quality=85, **more)
    return out.getvalue()


SRGB = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
PLACE = [
    f"-GPSLatitude={LAT}", "-GPSLatitudeRef=N", f"-GPSLongitude={LON}", "-GPSLongitudeRef=E",
    "-GPSAltitude=35", "-GPSDateStamp=2026:07:14",
]
CAMERA = [
    "-Make=Sample Camera", "-Model=Model T", "-EXIF:SerialNumber=SN-TEST-0001",
    "-Artist=Sample Person", "-DateTimeOriginal=2026:07:14 18:22:41", "-Software=Sample App 1.0",
]


def tagged(data, name, *args):
    """Write tags into a picture with ExifTool."""
    path = TMP / name
    path.write_bytes(data)
    run("exiftool", "-q", "-overwrite_original", *args, path)
    return path.read_bytes()


def segment(marker, body):
    return bytes([0xFF, marker]) + struct.pack(">H", len(body) + 2) + body


def behind_soi(data, *segments):
    return data[:2] + b"".join(segments) + data[2:]


def with_index(first, others):
    """Join pictures into one file with an MPF index. `others` is a list of (type, bytes)."""
    def body(entries):
        table = b"MM\0*\0\0\0\x08" + struct.pack(">H", 3)
        table += struct.pack(">HHI4s", 0xB000, 7, 4, b"0100")
        table += struct.pack(">HHII", 0xB001, 4, 1, len(entries))
        table += struct.pack(">HHII", 0xB002, 7, 16 * len(entries), 50) + b"\0\0\0\0"
        return b"MPF\0" + table + b"".join(struct.pack(">IIIHH", *e, 0, 0) for e in entries)

    # The index goes in front of the first table, behind the APP segments.
    at = first.index(b"\xff\xdb")
    size = len(segment(0xE2, body([(0, 0, 0)] * (len(others) + 1))))
    base = at + 8
    entries, place = [(0x030000, len(first) + size, 0)], len(first) + size
    for kind, data in others:
        entries.append((kind, len(data), place - base))
        place += len(data)
    return first[:at] + segment(0xE2, body(entries)) + first[at:] + b"".join(d for _, d in others)


XMP = b"http://ns.adobe.com/xap/1.0/\0"


def xmp(names, inner):
    return (
        '<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="Sample App 1.0">'
        '<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">'
        f'<rdf:Description rdf:about="" {names}>{inner}</rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end="w"?>'
    ).encode()


def video(name, *more):
    path = TMP / name
    run("ffmpeg", "-y", "-loglevel", "error", "-f", "lavfi", "-i", "testsrc2=size=64x48:rate=10:duration=1",
        "-f", "lavfi", "-i", "sine=frequency=440:duration=1", "-c:v", "libx264", "-pix_fmt", "yuv420p", "-c:a", "aac",
        "-b:a", "32k", *more, path)
    return path


def make_jpegs():
    small = jpeg(160, 120)
    photo = tagged(jpeg(icc_profile=SRGB), "photo.jpg", *PLACE, *CAMERA, "-Orientation#=6",
                   "-IPTC:By-line=Sample Person", "-IPTC:City=Paris", "-XMP-dc:Creator=Sample Person",
                   "-XMP-photoshop:City=Paris", "-Comment=Taken at home")
    (TMP / "thumb").write_bytes(small)
    (HERE / "photo.jpg").write_bytes(tagged(photo, "photo2.jpg", f"-ThumbnailImage<={TMP / 'thumb'}"))

    # Two views, as 3D cameras write them. Only the second one says where.
    left = tagged(jpeg(), "left.jpg", "-Make=Sample Camera")
    right = tagged(jpeg(shade=20), "right.jpg", *PLACE, *CAMERA)
    (HERE / "stereo.mpo").write_bytes(with_index(left, [(0x020002, right)]))

    # A preview behind the picture, as many cameras write it. Only the preview says where.
    (HERE / "preview.jpg").write_bytes(with_index(left, [(0x010001, right)]))

    # An HDR photo as Android phones write it, with the place in the brightness layer too.
    gain = tagged(jpeg(32, 24, 60), "gain.jpg", *PLACE)
    gain = behind_soi(gain, segment(0xE1, XMP + xmp(
        'xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" hdrgm:Version="1.0" hdrgm:GainMapMin="0" '
        'hdrgm:GainMapMax="3.5" hdrgm:Gamma="1" hdrgm:OffsetSDR="0.015625" hdrgm:OffsetHDR="0.015625" '
        'hdrgm:HDRCapacityMin="0" hdrgm:HDRCapacityMax="3.5" hdrgm:BaseRenditionIsHDR="False"', "")))
    first = tagged(jpeg(icc_profile=SRGB), "hdr.jpg", *PLACE, *CAMERA, "-Orientation#=6")
    first = behind_soi(first, segment(0xE1, XMP + xmp(
        'xmlns:hdrgm="http://ns.adobe.com/hdr-gain-map/1.0/" xmlns:dc="http://purl.org/dc/elements/1.1/" '
        'xmlns:Container="http://ns.google.com/photos/1.0/container/" '
        'xmlns:Item="http://ns.google.com/photos/1.0/container/item/" hdrgm:Version="1.0" dc:source="Sample Person"',
        '<Container:Directory><rdf:Seq><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="Primary" '
        'Item:Mime="image/jpeg"/></rdf:li><rdf:li rdf:parseType="Resource"><Container:Item Item:Semantic="GainMap" '
        f'Item:Mime="image/jpeg" Item:Length="{len(gain)}"/></rdf:li></rdf:Seq></Container:Directory>')))
    (HERE / "ultra-hdr.jpg").write_bytes(with_index(first, [(0, gain)]))

    # A motion photo: a short film with the place in it, behind a picture without one.
    film = video("film.mp4", "-metadata", f"location=+{LAT}+00{LON}/", "-movflags", "use_metadata_tags")
    film = film.read_bytes()
    still = behind_soi(jpeg(), segment(0xE1, XMP + xmp(
        'xmlns:GCamera="http://ns.google.com/photos/1.0/camera/" GCamera:MicroVideo="1" '
        f'GCamera:MicroVideoVersion="1" GCamera:MicroVideoOffset="{len(film)}"', "")))
    (HERE / "motion.jpg").write_bytes(still + film)

    # Notes a phone writes behind the picture.
    note = b"\0\0\x01\x0a\x0e\0\0\0Image_UTC_Data1784052161000"
    note += b"SEFH" + struct.pack("<IIHHII", 106, 1, 0, 0x0A01, len(note), len(note)) + struct.pack("<I", 24) + b"SEFT"
    (HERE / "trailer.jpg").write_bytes(jpeg() + note)


def chunk(name, body):
    return struct.pack(">I", len(body)) + name + body + struct.pack(">I", zlib.crc32(name + body))


def make_png():
    out = io.BytesIO()
    picture().save(out, "PNG", icc_profile=SRGB)
    data = tagged(out.getvalue(), "p.png", *PLACE, "-EXIF:Orientation#=6", "-XMP-dc:Creator=Sample Person")
    end = data.rindex(b"IEND") - 4
    extra = chunk(b"tEXt", b"parameters\0a lighthouse at night, Steps: 30")
    extra += chunk(b"zTXt", b"Comment\0\0" + zlib.compress(b"Sample Person was here"))
    (HERE / "picture.png").write_bytes(data[:end] + extra + data[end:])

    # Data behind the end marker, and data behind the compressed picture inside the IDAT chunk. The
    # second is what a cropped screenshot could keep of the part that was cut away.
    out = io.BytesIO()
    picture(shade=30).save(out, "PNG")
    data = out.getvalue()
    at = data.index(b"IDAT") - 4
    size = struct.unpack(">I", data[at:at + 4])[0]
    body = data[at + 8:at + 8 + size]
    left_over = zlib.compress(b"the part that was cut away " * 9)
    (HERE / "cropped.png").write_bytes(
        data[:at] + chunk(b"IDAT", body + left_over) + data[at + 12 + size:] + tagged(jpeg(), "x.jpg", *PLACE))


def make_webp_gif_tiff():
    data = io.BytesIO()
    picture().save(data, "WEBP", quality=80, icc_profile=SRGB)
    (HERE / "picture.webp").write_bytes(tagged(
        data.getvalue(), "p.webp", *PLACE, *CAMERA, "-EXIF:Orientation#=6", "-XMP-dc:Creator=Sample Person"))
    frames = [picture(shade=s) for s in (0, 40, 80)]
    data = io.BytesIO()
    frames[0].save(data, "WEBP", save_all=True, append_images=frames[1:], duration=100, loop=0,
                   exif=Image.open(HERE / "photo.jpg").info["exif"])
    (HERE / "moving.webp").write_bytes(data.getvalue())

    small = [f.quantize(16) for f in frames]
    data = io.BytesIO()
    small[0].save(data, "GIF", save_all=True, append_images=small[1:], duration=100, loop=0,
                  comment=b"Made by Sample Person")
    (HERE / "moving.gif").write_bytes(tagged(data.getvalue(), "m.gif", "-XMP-dc:Creator=Sample Person") + b"left over")

    data = io.BytesIO()
    pages = [picture(), picture(shade=50)]
    pages[0].save(data, "TIFF", compression="tiff_lzw", save_all=True, append_images=pages[1:])
    (HERE / "scan.tif").write_bytes(tagged(
        data.getvalue(), "s.tif", *PLACE, *CAMERA, "-EXIF:Orientation#=6", "-XMP-dc:Creator=Sample Person",
        "-IPTC:City=Paris", "-DocumentName=home/plan.tif", "-HostComputer=sample-laptop"))


def make_heif():
    exif = Image.open(HERE / "photo.jpg").getexif().tobytes()
    packet = xmp('xmlns:dc="http://purl.org/dc/elements/1.1/" dc:source="Sample Person"', "")
    whole = picture(256, 192)
    whole.info["thumbnails"] = [64]
    whole.save(HERE / "photo.heic", quality=60, exif=exif, xmp=packet)
    picture(128, 96).save(HERE / "picture.avif", quality=60, exif=exif, xmp=packet, icc_profile=SRGB)


def make_svg_pdf():
    inside = base64.b64encode((HERE / "photo.jpg").read_bytes()).decode()
    (HERE / "drawing.svg").write_text(f'''<?xml version="1.0" encoding="UTF-8"?>
<!-- Created by Sample Person -->
<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
     xmlns:inkscape="http://www.inkscape.org/namespaces/inkscape"
     xmlns:sodipodi="http://sodipodi.sourceforge.net/DTD/sodipodi-0.dtd"
     width="64" height="48" inkscape:version="1.3" sodipodi:docname="house plan.svg"
     inkscape:export-filename="/home/sample/house plan.png">
  <metadata><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"
    xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:creator>Sample Person</dc:creator></rdf:RDF></metadata>
  <sodipodi:namedview inkscape:window-width="1920" />
  <title>A yellow dot</title>
  <g inkscape:label="Kitchen" id="layer1"><circle cx="20" cy="20" r="8" fill="#fc3"/></g>
  <image width="32" height="24" xlink:href="data:image/jpeg;base64,{inside}"/>
</svg>
''')
    page = canvas.Canvas(str(HERE / "letter.pdf"), pagesize=(200, 100))
    page.setAuthor("Sample Person")
    page.setTitle("A letter")
    page.drawString(20, 50, "Hello")
    page.save()


def make_videos():
    subs = TMP / "gps.srt"
    subs.write_text(f"1\n00:00:00,000 --> 00:00:01,000\nGPS ({LAT}, {LON}, 35)\n")
    talk = TMP / "talk.srt"
    talk.write_text("1\n00:00:00,000 --> 00:00:01,000\nGood morning\n")
    plain = video("clip.mp4", "-metadata", f"location=+{LAT}+00{LON}/", "-metadata", "title=Holiday",
                  "-metadata", "creation_time=2026-07-14T18:22:41Z")
    path = TMP / "drone.mp4"
    run("ffmpeg", "-y", "-loglevel", "error", "-i", plain, "-i", subs, "-i", talk, "-map", "0", "-map", "1", "-map", "2",
        "-c", "copy", "-c:s", "mov_text", "-map_metadata", "0", "-movflags", "+faststart", path)
    (HERE / "clip.mp4").write_bytes(path.read_bytes())
    path = video("phone.mov", "-metadata", "creation_time=2026-07-14T18:22:41Z", "-timecode", "01:00:00:00")
    run("exiftool", "-q", "-overwrite_original", f"-Keys:GPSCoordinates={LAT}, {LON}, 35", "-Keys:Make=Sample Camera",
        "-Keys:Model=Model T", "-UserData:Author=Sample Person", path)
    (HERE / "phone.mov").write_bytes(path.read_bytes())


if __name__ == "__main__":
    make_jpegs()
    make_png()
    make_webp_gif_tiff()
    make_heif()
    make_svg_pdf()
    make_videos()
    for path in sorted(HERE.iterdir()):
        if path.suffix != ".py":
            print(f"{path.stat().st_size:>8}  {path.name}")
    sys.exit(0)
