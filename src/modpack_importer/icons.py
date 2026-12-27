"""Modpack icon fetching, resizing, and Base64 PNG Data URI encoding."""

from __future__ import annotations

import base64
import io
import urllib.request
from collections.abc import Callable
from pathlib import Path

from .models import CurseForgeInstance

ICON_SIZE = (128, 128)
_PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
_USER_AGENT = "modpack-importer/0.1.0"

try:
    from PIL import Image, ImageOps

    _HAS_PILLOW = True
except ImportError:  # pragma: no cover - fallback when Pillow isn't installed
    Image = None  # type: ignore[assignment]
    ImageOps = None  # type: ignore[assignment]
    _HAS_PILLOW = False


def image_bytes_to_data_uri(raw_bytes: bytes) -> str:
    """Convert raw image bytes into a 128x128 PNG Base64 Data URI."""
    if _HAS_PILLOW:
        with Image.open(io.BytesIO(raw_bytes)) as img:
            rgba = img.convert("RGBA")
            contained = ImageOps.contain(rgba, ICON_SIZE, Image.Resampling.LANCZOS)
            canvas = Image.new("RGBA", ICON_SIZE, (0, 0, 0, 0))
            offset_x = (ICON_SIZE[0] - contained.width) // 2
            offset_y = (ICON_SIZE[1] - contained.height) // 2
            canvas.paste(contained, (offset_x, offset_y), contained)

            buf = io.BytesIO()
            canvas.save(buf, format="PNG", optimize=True)
            png_bytes = buf.getvalue()
    elif raw_bytes.startswith(_PNG_SIGNATURE):
        png_bytes = raw_bytes
    else:
        raise RuntimeError("Pillow is required to convert non-PNG icons.")

    encoded = base64.b64encode(png_bytes).decode("ascii")
    return f"data:image/png;base64,{encoded}"


def download_bytes(url: str, timeout: float = 15.0) -> bytes:
    """Fetch raw bytes from a URL with a standard User-Agent header."""
    req = urllib.request.Request(url, headers={"User-Agent": _USER_AGENT})
    with urllib.request.urlopen(req, timeout=timeout) as resp:
        return resp.read()


def resolve_instance_icon(
    instance: CurseForgeInstance,
    custom_icon: Path | None = None,
    *,
    downloader: Callable[[str], bytes] = download_bytes,
) -> tuple[str | None, str | None]:
    """Resolve the launcher profile icon Data URI for an instance.

    Returns `(data_uri, warning_message)`. Missing or failed remote icons yield
    `(None, warning)` instead of aborting the import.
    """
    if custom_icon is not None:
        resolved = custom_icon.expanduser()
        if not resolved.is_file():
            raise FileNotFoundError(f"Custom icon file not found: {resolved}")
        return image_bytes_to_data_uri(resolved.read_bytes()), None

    if instance.profile_image_path is not None and instance.profile_image_path.is_file():
        try:
            raw = instance.profile_image_path.read_bytes()
            return image_bytes_to_data_uri(raw), None
        except Exception as exc:
            return None, f"Could not read local profile icon ({instance.profile_image_path}): {exc}"

    if instance.thumbnail_url:
        try:
            raw = downloader(instance.thumbnail_url)
            return image_bytes_to_data_uri(raw), None
        except Exception as exc:
            return None, f"Could not fetch modpack icon: {exc}"

    return None, None
