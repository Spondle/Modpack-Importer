"""Tests for icon resizing, encoding, priority, and graceful fallback."""

from __future__ import annotations

import base64
import io
from pathlib import Path

import pytest
from PIL import Image

from modpack_importer.icons import ICON_SIZE, image_bytes_to_data_uri, resolve_instance_icon
from modpack_importer.models import CurseForgeInstance, LoaderType, ModLoaderInfo


def _make_image_bytes(size: tuple[int, int], fmt: str = "PNG", color=(255, 0, 0)) -> bytes:
    buf = io.BytesIO()
    img = Image.new("RGB", size, color)
    img.save(buf, format=fmt)
    return buf.getvalue()


def _make_instance(
    tmp_path: Path,
    *,
    profile_image_path: Path | None = None,
    thumbnail_url: str | None = None,
) -> CurseForgeInstance:
    return CurseForgeInstance(
        name="TestPack",
        instance_dir=tmp_path,
        mc_version="1.21.1",
        loader=ModLoaderInfo(LoaderType.FABRIC, "0.16.5", "1.21.1"),
        profile_image_path=profile_image_path,
        thumbnail_url=thumbnail_url,
    )


def test_image_bytes_to_data_uri_resizes_nonsquare_jpeg() -> None:
    raw_jpeg = _make_image_bytes((400, 200), fmt="JPEG", color=(30, 120, 200))
    uri = image_bytes_to_data_uri(raw_jpeg)

    assert uri.startswith("data:image/png;base64,")
    png_bytes = base64.b64decode(uri.split(",", 1)[1])
    with Image.open(io.BytesIO(png_bytes)) as out:
        assert out.format == "PNG"
        assert out.size == ICON_SIZE
        assert out.mode == "RGBA"


def test_resolve_icon_custom_priority(tmp_path: Path) -> None:
    custom = tmp_path / "custom.png"
    local = tmp_path / "local.png"
    custom.write_bytes(_make_image_bytes((64, 64), color=(1, 2, 3)))
    local.write_bytes(_make_image_bytes((64, 64), color=(4, 5, 6)))
    inst = _make_instance(tmp_path, profile_image_path=local, thumbnail_url="https://example.com/a.png")

    called = False

    def fake_dl(_url: str) -> bytes:
        nonlocal called
        called = True
        return b""

    uri, warn = resolve_instance_icon(inst, custom_icon=custom, downloader=fake_dl)
    assert uri is not None and uri.startswith("data:image/png;base64,")
    assert warn is None
    assert not called


def test_resolve_icon_custom_missing_raises(tmp_path: Path) -> None:
    inst = _make_instance(tmp_path)
    with pytest.raises(FileNotFoundError):
        resolve_instance_icon(inst, custom_icon=tmp_path / "missing.png")


def test_resolve_icon_uses_local_profile_image(tmp_path: Path) -> None:
    local = tmp_path / "profile.png"
    local.write_bytes(_make_image_bytes((96, 96), color=(10, 20, 30)))
    inst = _make_instance(tmp_path, profile_image_path=local)

    uri, warn = resolve_instance_icon(inst)
    assert uri is not None and uri.startswith("data:image/png;base64,")
    assert warn is None


def test_resolve_icon_downloads_thumbnail(tmp_path: Path) -> None:
    inst = _make_instance(tmp_path, thumbnail_url="https://mediafilez.forgecdn.net/icon.jpg")
    raw = _make_image_bytes((256, 256), fmt="JPEG")

    uri, warn = resolve_instance_icon(inst, downloader=lambda _url: raw)
    assert uri is not None and uri.startswith("data:image/png;base64,")
    assert warn is None


def test_resolve_icon_download_failure_returns_warning(tmp_path: Path) -> None:
    inst = _make_instance(tmp_path, thumbnail_url="https://example.com/broken.png")

    def boom(_url: str) -> bytes:
        raise ConnectionError("offline")

    uri, warn = resolve_instance_icon(inst, downloader=boom)
    assert uri is None
    assert warn is not None
    assert "offline" in warn
