#!/usr/bin/env python3
"""Build BYOLD and NightmareCatcher for packaging or local installation."""
import argparse
import calendar
from datetime import datetime, timedelta, timezone
import hashlib
import json
import mmap
import os
from pathlib import Path
import platform
import plistlib
import re
import shlex
import shutil
import struct
import subprocess
import sys
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parent.parent


def build_env(args, cef):
    env = dict(os.environ, CEF_PATH=str(cef))
    env.pop('BYOLD_EXPIRES', None)
    if args.expires is not None:
        env['BYOLD_EXPIRES'] = str(args.expires)
    return env


def public_metadata(args):
    path = ROOT / 'dist' / args.label / 'meta.json'
    if path.is_file():
        return json.loads(path.read_text())
    now = datetime.now(timezone.utc).date()
    year, month = now.year + (now.month == 12), now.month % 12 + 1
    expires = now.replace(year=year, month=month, day=min(now.day, calendar.monthrange(year, month)[1]))
    return dict(date=now.isoformat(), expires=expires.isoformat())


def verify_expiry(env, *binaries):
    value = env.get('BYOLD_EXPIRES')
    expires = int(value) if value is not None else None
    if any(info.get('expires') != expires or ('nottester' in info['flags']) != (expires is not None) for info in binaries):
        raise ValueError('Client and hub expiry must match the CDN metadata')


def run(*args, env=None):
    subprocess.run([str(arg) for arg in args], cwd=ROOT, env=env, check=True)


def digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def inspect_binary(binary, flag, env, runner=()):
    result = subprocess.run([*runner, str(binary), flag], env=env,
                            capture_output=True, text=True, check=True, timeout=90)
    return json.loads(result.stdout)


def binary_info(binary, cef, env, runner=()):
    env = dict(env, LD_LIBRARY_PATH=str(cef) + os.pathsep + env.get('LD_LIBRARY_PATH', ''))
    info = inspect_binary(binary, '--build-info', env, runner)
    if not isinstance(info['code'], str) or not isinstance(info['version'], str):
        raise ValueError(f'Invalid build code/version from {binary}')
    if not isinstance(info['flags'], list) or not all(isinstance(flag, str) for flag in info['flags']):
        raise ValueError(f'Invalid feature flags from {binary}')
    return info


def bundle(output, payload, cef, arch, label, env):
    client, hub = (binary_info(payload / name, cef, env) for name in ('nightmarecatcher', 'byold'))
    verify_expiry(env, client, hub)
    flags = set(client['flags']) | set(hub['flags'])
    manifest = dict(format=1, build=label, platform='linux', architecture=arch,
                    client_version=client['version'], hub_version=hub['version'],
                    client_build=client, hub_build=hub, variation='reference',
                    debug='debug' in flags, tracy='tracy' in flags,
                    hub='bin/byold', client='client/nightmarecatcher')
    runtime = ['icudtl.dat', 'resources.pak', 'chrome_100_percent.pak', 'chrome_200_percent.pak',
               'v8_context_snapshot.bin', 'locales', 'libcef.so', 'chrome-sandbox']
    for name in runtime:
        if not (cef / name).exists():
            raise ValueError(f'Missing CEF runtime component: {cef / name}')
    runtime += [name for name in ('libvk_swiftshader.so', 'libvulkan.so.1', 'vk_swiftshader_icd.json',
                                 'CREDITS.html', 'LICENSE.txt') if (cef / name).exists()]
    files = [(payload / 'byold', manifest['hub']), (payload / 'nightmarecatcher', manifest['client']),
             (payload / 'nightmarecatcher-helper', 'client/nightmarecatcher-helper'),
             (ROOT / 'hub/ui/ASSET-CREDITS.md', 'licenses/byold-icons.md'),
             (ROOT / 'client/ui/ASSET-CREDITS.md', 'licenses/nightmarecatcher.md'),
             (ROOT / 'client/ui/FONT-OUTLINE-LICENSE.txt', 'licenses/font-outline.txt'),
             (ROOT / 'client/ui/NotoEmoji-OFL.txt', 'licenses/noto-emoji-ofl.txt')]
    for name in runtime:
        source = payload / name if name == 'libcef.so' else cef / name
        if source.is_dir():
            files += [(path, f'client/{name}/{path.relative_to(source).as_posix()}')
                      for path in sorted(source.rglob('*')) if path.is_file()]
        else:
            files.append((source, f'client/{name}'))
    machine = {'x86_64': 62, 'aarch64': 183}[arch]
    for path, _ in files:
        with path.open('rb') as file:
            header = file.read(20)
        if header[:4] == b'\x7fELF' and (header[4:6] != b'\x02\x01' or int.from_bytes(header[18:20], 'little') != machine):
            raise ValueError(f'Wrong ELF architecture for {arch}: {path}')
    temporary = output.with_suffix('.zip.partial')
    try:
        with zipfile.ZipFile(temporary, 'w', zipfile.ZIP_DEFLATED, compresslevel=3) as archive:
            archive.writestr('manifest.json', json.dumps(manifest, indent=2))
            for source, destination in files:
                archive.write(source.resolve(strict=True), destination)
        temporary.replace(output)
    finally:
        temporary.unlink(missing_ok=True)
    return manifest


def make_appimage(binary, output, tool, icons, arch, library_dir, env):
    with tempfile.TemporaryDirectory(prefix='.appdir-', dir=output.parent) as temporary:
        root = Path(temporary) / 'Adderall.AppDir'
        (root / 'usr/bin').mkdir(parents=True)
        (root / 'usr/lib').mkdir()
        shutil.copy2(binary, root / 'usr/bin/adderall')
        for name in ('AppRun', 'adderall.desktop'):
            shutil.copy2(ROOT / 'installer' / name, root / name)
        (root / 'AppRun').chmod(0o755)
        for name in ('application-x-executable.png', '.DirIcon'):
            shutil.copy2(icons / 'application-x-executable.png', root / name)
        shutil.copytree(icons / 'LICENSES', root / 'usr/share/licenses/placeholder-icon')
        credits = root / 'usr/share/licenses/nightmarecatcher'
        credits.mkdir(parents=True)
        for name in ('ASSET-CREDITS.md', 'FONT-OUTLINE-LICENSE.txt', 'NotoEmoji-OFL.txt'):
            shutil.copy2(ROOT / 'client/ui' / name, credits / name)
        if library_dir:
            dependencies = subprocess.check_output(['readelf', '-d', str(binary)], text=True)
            for name in ('libgcc_s.so.1', 'libstdc++.so.6'):
                if f'[{name}]' not in dependencies:
                    continue
                candidates = [library_dir / name, library_dir.parent.parent / 'usr/lib' / library_dir.name / name]
                library = next((path for path in candidates if path.is_file()), None)
                if library is None:
                    raise ValueError(f'Missing target runtime library: {name} under {library_dir}')
                shutil.copy2(library.resolve(), root / 'usr/lib' / name)
        else:
            libraries = subprocess.check_output(['ldd', str(binary)], text=True)
            for name, path in re.findall(r'(\S+)\s+=>\s+(/\S+)', libraries):
                if name in ('libgcc_s.so.1', 'libstdc++.so.6'):
                    shutil.copy2(Path(path).resolve(), root / 'usr/lib' / name)
        staged = Path(temporary) / output.name
        run(tool, '--no-appstream', '--comp', 'zstd',
            '--mksquashfs-opt', '-processors', '--mksquashfs-opt', '1', root, staged,
            env=dict(env, ARCH=arch, APPIMAGE_EXTRACT_AND_RUN='1'))
        staged.replace(output)
    output.chmod(0o755)


def install_local(args, cargo, binaries, archive, env):
    env = env.copy()
    env.pop('ADDERALL_BUNDLE', None)
    run(*cargo, '-p', 'adderall', '--bin', 'adderall', env=env)
    installer = binaries / ('adderall.exe' if sys.platform == 'win32' else 'adderall')
    print('Installing locally. Adderall will close running BYOLD and NightmareCatcher processes.', flush=True)
    run(installer, '--install-bundle', archive, *(['--keep-old'] if args.keep_old else []), env=env)


def build(args):
    arch = {'arm64': 'aarch64', 'amd64': 'x86_64'}.get(platform.machine(), platform.machine())
    if sys.platform != 'linux' or arch not in ('x86_64', 'aarch64'):
        raise ValueError('Run this build on Linux x86_64 or aarch64.')
    if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
        raise ValueError('Use a simple build label, not a path.')
    target = f'{arch}-unknown-linux-gnu'
    libraries = args.libs.resolve() / arch
    cef = (args.cef or libraries / 'cef').resolve()
    tool = libraries / 'appimagetool.AppImage'
    required = [cef / 'libcef.so', cef / 'archive.json']
    if not args.install:
        required.append(tool)
    for path in required:
        if not path.is_file():
            raise ValueError(f'Missing {path}. Populate libs/ first (git lfs pull for a clone).')
    env = build_env(args, cef)
    env.setdefault('CEF_DOWNLOAD_URL', 'file:///missing-source-built-cef')
    env.setdefault('CARGO_BUILD_JOBS', '8')
    env.setdefault('CARGO_INCREMENTAL', '0')
    sysroot = args.sysroot.resolve(strict=True) if args.sysroot else None
    multiarch = f'{arch}-linux-gnu'
    library_dir = None
    if sysroot:
        library_paths = [sysroot / base / multiarch for base in ('usr/lib', 'lib')]
        library_paths += [sysroot / 'usr/lib', sysroot / 'lib']
        library_paths = [path for path in library_paths if path.is_dir()]
        if not (sysroot / 'usr/include').is_dir() or not library_paths:
            raise ValueError('The sysroot must contain usr/include and target libraries.')
        key = f'CARGO_TARGET_{target.upper().replace("-", "_")}_RUSTFLAGS'
        encoded = env.pop('CARGO_ENCODED_RUSTFLAGS', '')
        flags = encoded.split('\x1f') if encoded else shlex.split(env.pop('RUSTFLAGS', '')) + shlex.split(env.get(key, ''))
        flags += ['-C', f'link-arg=--sysroot={sysroot}', '-C', 'link-arg=-Wl,--allow-shlib-undefined']
        for path in library_paths:
            flags += ['-C', f'link-arg=-L{path}', '-C', f'link-arg=-Wl,-rpath-link,{path}']
        env['CARGO_ENCODED_RUSTFLAGS'] = '\x1f'.join(flags)
        for name in ('CFLAGS', 'CXXFLAGS'):
            key = f'{name}_{target.replace("-", "_")}'
            flags = [f'--sysroot={sysroot}']
            include = sysroot / 'usr/include' / multiarch
            if include.is_dir():
                flags += ['-isystem', str(include)]
            env[key] = shlex.join(shlex.split(env.get(key, env.get(name, ''))) + flags)
        pkgconfig = [path / 'pkgconfig' for path in library_paths] + [sysroot / 'usr/share/pkgconfig']
        env.update(PKG_CONFIG_ALLOW_CROSS='1', PKG_CONFIG_SYSROOT_DIR=str(sysroot),
                   PKG_CONFIG_LIBDIR=os.pathsep.join(str(path) for path in pkgconfig))
        library_dir = next((path for path in library_paths if (path / 'libgcc_s.so.1').is_file()), None)
        if library_dir is None and not args.install:
            raise ValueError('The sysroot is missing libgcc_s.so.1 for AppImage packaging.')
    cargo = ['cargo', 'build', '--locked', '--target', target]
    if args.offline:
        cargo.append('--offline')
    if args.release:
        cargo.append('--release')
    defaults = ['--no-default-features'] if args.no_default_features else []
    run(*cargo, '-p', 'nightmarecatcher', *defaults,
        *(['--features', args.features] if args.features else []), env=env)
    hub_features = ','.join(filter(None, ['desktop', args.hub_features]))
    run(*cargo, '-p', 'byold', '--bin', 'byold', *defaults, '--features', hub_features, env=env)
    target_dir = Path(env.get('CARGO_TARGET_DIR', ROOT / 'target'))
    if not target_dir.is_absolute():
        target_dir = ROOT / target_dir
    binaries = target_dir / target / ('release' if args.release else 'debug')
    dist = args.dist
    dist.mkdir(parents=True, exist_ok=True)
    archive = dist / f'reference-linux-{arch}.zip'
    installer = dist / f'Adderall-linux-{arch}'
    appimage = dist / f'Adderall-{arch}.AppImage'
    with tempfile.TemporaryDirectory(prefix='.payload-', dir=dist) as temporary:
        payload = Path(temporary)
        for name in ('nightmarecatcher', 'nightmarecatcher-helper', 'byold'):
            run('strip', '-o', payload / name, binaries / name)
        run('strip', '-o', payload / 'libcef.so', cef / 'libcef.so')
        bundle(archive, payload, cef, arch, args.label, env)
        if args.install:
            return install_local(args, cargo, binaries, archive, env)
        run(*cargo, '-p', 'adderall', '--bin', 'adderall', env=dict(env, ADDERALL_BUNDLE=str(archive)))
        run('strip', '-o', installer, binaries / 'adderall')
        make_appimage(installer, appimage, tool, args.libs.resolve() / 'icons', arch, library_dir, env)
        with zipfile.ZipFile(archive) as zipped:
            manifest = json.loads(zipped.read('manifest.json'))
            assert manifest['build'] == args.label
            flags = set(manifest['client_build']['flags']) | set(manifest['hub_build']['flags'])
            assert manifest['debug'] == ('debug' in flags) and manifest['tracy'] == ('tracy' in flags)
            assert zipped.testzip() is None, 'Corrupt bundle entry'
            for key, name in [('hub', 'byold'), ('client', 'nightmarecatcher'), ('cef', 'libcef.so')]:
                entry = manifest[key] if key != 'cef' else 'client/libcef.so'
                with zipped.open(entry) as file:
                    assert hashlib.file_digest(file, 'sha256').hexdigest() == digest(payload / name), entry
    artifacts = (installer, appimage, archive)
    (dist / 'SHA256SUMS').write_text(''.join(f'{digest(path)}  {path.name}\n' for path in artifacts))
    metadata = dict(manifest, installer_version=tomllib.loads((ROOT / 'installer/Cargo.toml').read_text())['package']['version'],
                    cef_sha256=digest(cef / 'libcef.so'), sysroot=str(sysroot) if sysroot else None)
    (dist / 'BUILD.json').write_text(json.dumps(metadata, indent=2) + '\n')
    if args.expires is not None:
        public = public_metadata(args)
        public['flags'] = manifest['client_build']['flags']
        (dist / 'meta.json').write_text(json.dumps(public, indent=2) + '\n')
    for path in (binaries / 'nightmarecatcher', binaries / 'nightmarecatcher-helper', binaries / 'byold', installer, cef / 'libcef.so'):
        symbols = subprocess.check_output(['objdump', '-T', str(path)], text=True)
        versions = re.findall(r'GLIBC_(\d+(?:\.\d+)+)', symbols)
        floor = max(versions, key=lambda version: tuple(map(int, version.split('.'))), default='unknown')
        print(f'{path.name}: highest imported GLIBC_{floor}', flush=True)
    print(f'Verified {appimage}\nClient: {manifest["client_version"]}\nHub: {manifest["hub_version"]}', flush=True)


def build_windows(args):
    cross = sys.platform != 'win32'
    if (cross and sys.platform != 'linux') or platform.machine().lower() not in ('amd64', 'x86_64'):
        raise ValueError('Build Windows x64 on Windows or Linux x64.')
    if args.sysroot:
        raise ValueError('--sysroot is for Linux builds only.')
    if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
        raise ValueError('Use a simple build label, not a path.')
    cef = (args.cef or args.libs / 'x86_64/cef-windows').resolve()
    required = ['libcef.dll', 'chrome_elf.dll', 'icudtl.dat', 'resources.pak', 'chrome_100_percent.pak',
                'chrome_200_percent.pak', 'locales']
    snapshots = [name for name in ('v8_context_snapshot.bin', 'snapshot_blob.bin') if (cef / name).is_file()]
    if not snapshots:
        raise ValueError(f'Missing V8 startup snapshot in {cef}')
    for name in (*required, 'libcef.lib', 'archive.json', 'CMakeLists.txt'):
        if not (cef / name).exists():
            raise ValueError(f'Missing CEF component {name} in {cef}')
    env = build_env(args, cef)
    env.setdefault('CEF_DOWNLOAD_URL', 'file:///missing-source-built-cef')
    env.setdefault('CARGO_INCREMENTAL', '0')
    target = 'x86_64-pc-windows-msvc'
    runner = ('wine',) if cross else ()
    cargo = ['cargo', 'xwin', 'build', '--target', target, '--locked'] if cross else ['cargo', 'build', '--locked']
    if args.offline:
        cargo.append('--offline')
    if args.release:
        cargo.append('--release')
    defaults = ['--no-default-features'] if args.no_default_features else []
    run(*cargo, '-p', 'nightmarecatcher', *defaults,
        *(['--features', args.features] if args.features else []), env=env)
    hub_features = ','.join(filter(None, ['desktop', args.hub_features]))
    run(*cargo, '-p', 'byold', '--bin', 'byold', *defaults, '--features', hub_features, env=env)
    target_dir = Path(env.get('CARGO_TARGET_DIR', ROOT / 'target'))
    if not target_dir.is_absolute():
        target_dir = ROOT / target_dir
    binaries = (target_dir / target if cross else target_dir) / ('release' if args.release else 'debug')
    optional = ['d3dcompiler_47.dll', 'dxcompiler.dll', 'dxil.dll', 'vk_swiftshader.dll', 'vk_swiftshader_icd.json',
                'vulkan-1.dll', 'CREDITS.html', 'LICENSE.txt']
    files = [(binaries / 'byold.exe', 'bin/byold.exe'), (binaries / 'nightmarecatcher.exe', 'client/nightmarecatcher.exe'),
             (binaries / 'nightmarecatcher-helper.exe', 'client/nightmarecatcher-helper.exe'),
             (ROOT / 'hub/ui/ASSET-CREDITS.md', 'licenses/byold-icons.md'),
             (ROOT / 'client/ui/ASSET-CREDITS.md', 'licenses/nightmarecatcher.md'),
             (ROOT / 'client/ui/FONT-OUTLINE-LICENSE.txt', 'licenses/font-outline.txt'),
             (ROOT / 'client/ui/NotoEmoji-OFL.txt', 'licenses/noto-emoji-ofl.txt')]
    for name in required + snapshots + optional:
        source = cef / name
        if not source.exists():
            continue
        if source.is_dir():
            files += [(path, f'client/{name}/{path.relative_to(source).as_posix()}')
                      for path in sorted(source.rglob('*')) if path.is_file()]
        else:
            files.append((source, f'client/{name}'))
    libcef = next(source for source, destination in files if destination == 'client/libcef.dll')
    # release builds don't get libcef.dll copied next to the exe, so let the loader find it on PATH
    cef_env = dict(env, PATH=str(libcef.parent) + os.pathsep + env.get('PATH', ''))
    client = binary_info(binaries / 'nightmarecatcher.exe', binaries, cef_env, runner)
    hub = binary_info(binaries / 'byold.exe', binaries, env, runner)
    verify_expiry(env, client, hub)
    flags = set(client['flags']) | set(hub['flags'])
    manifest = dict(format=1, build=args.label, platform='windows', architecture='x86_64',
                    client_version=client['version'], hub_version=hub['version'],
                    client_build=client, hub_build=hub, variation='reference',
                    debug='debug' in flags, tracy='tracy' in flags,
                    hub='bin/byold.exe', client='client/nightmarecatcher.exe')
    dist = args.dist
    dist.mkdir(parents=True, exist_ok=True)
    archive = dist / 'reference-windows-x86_64.zip'
    temporary = archive.with_suffix('.zip.partial')
    try:
        with zipfile.ZipFile(temporary, 'w', zipfile.ZIP_DEFLATED, compresslevel=3) as zipped:
            zipped.writestr('manifest.json', json.dumps(manifest, indent=2))
            for source, destination in files:
                zipped.write(source.resolve(strict=True), destination)
        temporary.replace(archive)
    finally:
        temporary.unlink(missing_ok=True)
    if args.install:
        return install_local(args, cargo, binaries, archive, env)
    run(*cargo, '-p', 'adderall', '--bin', 'adderall', env=dict(env, ADDERALL_BUNDLE=str(archive)))
    installer = dist / 'Adderall-windows-x86_64.exe'
    shutil.copy2(binaries / 'adderall.exe', installer)
    for binary in (binaries / 'byold.exe', binaries / 'nightmarecatcher.exe',
                   binaries / 'nightmarecatcher-helper.exe', installer, libcef, cef / 'chrome_elf.dll'):
        if re.search(rb'(?:vcruntime|msvcp|concrt)140[^\\/\x00 ]{0,20}\.dll\x00', binary.read_bytes(), re.I):
            raise ValueError(f'{binary.name} still requires a VC++ runtime DLL not included with Windows')
    embedded = inspect_binary(installer, '--inspect', env, runner)
    if (embedded['build'], embedded['client_version']) != (args.label, client['version']):
        raise ValueError(f'{installer.name} did not embed this build\'s bundle')
    (dist / 'SHA256SUMS').write_text(''.join(f'{digest(path)}  {path.name}\n' for path in (installer, archive)))
    metadata = dict(manifest, installer_version=tomllib.loads((ROOT / 'installer/Cargo.toml').read_text())['package']['version'],
                    cef_sha256=digest(libcef))
    (dist / 'BUILD.json').write_text(json.dumps(metadata, indent=2) + '\n')
    print(f'Built {installer}\nClient: {client["version"]}\nHub: {hub["version"]}', flush=True)


MAC_HELPERS = ('', ' (GPU)', ' (Renderer)', ' (Plugin)', ' (Alerts)')


def write_info_plist(contents, name, identifier, version, helper=False):
    info = dict(CFBundleName=name, CFBundleDisplayName=name, CFBundleExecutable=name, CFBundleIdentifier=identifier,
                CFBundlePackageType='APPL', CFBundleInfoDictionaryVersion='6.0', CFBundleSignature='????',
                CFBundleVersion=version, CFBundleShortVersionString=version, LSMinimumSystemVersion='13.0',
                NSHighResolutionCapable=True, LSEnvironment=dict(MallocNanoZone='0'))
    if helper:
        info['LSUIElement'] = '1'
    else:
        info['CFBundleIconFile'] = 'icon.icns'
    with (contents / 'Info.plist').open('wb') as file:
        plistlib.dump(info, file)


def make_icns(png, output, cross=False):
    if cross:
        data = png.read_bytes()
        if struct.unpack_from('>II', data, 16) != (256, 256):
            raise ValueError('Cross-packaging requires a 256x256 PNG icon.')
        output.write_bytes(struct.pack('>4sI4sI', b'icns', len(data) + 16, b'ic08', len(data) + 8) + data)
        return
    with tempfile.TemporaryDirectory() as scratch:
        iconset = Path(scratch) / 'icon.iconset'
        iconset.mkdir()
        for size in (16, 32, 128, 256):
            for scale in (1, 2):
                if size * scale <= 256:
                    suffix = '@2x' if scale == 2 else ''
                    run('sips', '-z', size * scale, size * scale, png, '--out', iconset / f'icon_{size}x{size}{suffix}.png')
        run('iconutil', '-c', 'icns', iconset, '-o', output)


def mac_bundle(archive, app, manifest=None):
    with zipfile.ZipFile(archive, 'w', zipfile.ZIP_DEFLATED, compresslevel=3) as zipped:
        if manifest is not None:
            zipped.writestr('manifest.json', json.dumps(manifest, indent=2))
        for path in sorted(app.rglob('*')):
            name = path.relative_to(app.parent).as_posix()
            if path.is_symlink():
                info = zipfile.ZipInfo(name)
                info.create_system = 3
                info.external_attr = path.lstat().st_mode << 16
                zipped.writestr(info, os.readlink(path))
            else:
                zipped.write(path, name)
        assert zipped.testzip() is None


def cross_macos_info(args, versions):
    def value(file, constant):
        return re.search(rf'\bconst {constant}:[^=]+=\s*"?([\w.]+)', file.read_text())[1]

    def info(code, features, name, available):
        toml = tomllib.loads((ROOT / name / 'Cargo.toml').read_text())
        enabled = set(features.split(','))
        if not args.no_default_features:
            enabled.update(toml['features']['default'])
        flags = [flag for flag in available if flag in enabled]
        build = dict(code=code, flags=flags, version=f'v{code}[{",".join(flags)}]')
        if args.expires is not None:
            build['expires'] = args.expires
        return build

    login = ROOT / 'wire/src/client/login.rs'
    revision = value(ROOT / 'client/src/build_info.rs', 'REVISION')
    code = f'{value(login, "VERSION")}.{value(login, "BUILD")}-{revision}'
    return (info(code, args.features, 'client', ('rc', 'rc2', 'debug', 'tracy', 'nottester')),
            info(versions['hub'], args.hub_features, 'hub', ('rc', 'rc2', 'debug', 'nottester')))


def verify_embedded_archive(installer, archive):
    with archive.open('rb') as payload, installer.open('rb') as binary:
        with mmap.mmap(binary.fileno(), 0, access=mmap.ACCESS_READ) as image:
            offset = image.find(payload.read(128))
            payload.seek(0)
            for chunk in iter(lambda: payload.read(2**20), b''):
                if offset < 0 or image[offset:offset + len(chunk)] != chunk:
                    raise ValueError('Adderall did not embed this macOS bundle')
                offset += len(chunk)


def verify_macos_adhoc(path):
    diagnostics = subprocess.run(['rcodesign', 'verify', str(path)], text=True, capture_output=True)
    if diagnostics.returncode == 0:
        return
    # rcodesign 0.29 reports an empty CMS as an error for ad-hoc signatures.
    if (diagnostics.stdout + diagnostics.stderr).count('CMS error: missing further values (at position 0)') != 1:
        raise ValueError(f'{path}: {diagnostics.stdout}{diagnostics.stderr}')
    signature = subprocess.check_output(['rcodesign', 'print-signature-info', str(path)], text=True)
    if 'CodeSignatureFlags(ADHOC)' not in signature or 'cms: null' not in signature:
        raise ValueError(f'{path}: expected an ad-hoc signature')
    errors = '\n'.join(line for line in (diagnostics.stdout + diagnostics.stderr).splitlines()
                       if not line.startswith(('CMS error: missing further values (at position 0)',
                                               '(the verify command is known to be buggy',
                                               'Error: problems reported during verification')))
    if errors.strip():
        raise ValueError(f'{path}: {errors}')


def build_macos(args):
    cross = sys.platform == 'linux'
    if not cross and (sys.platform != 'darwin' or platform.machine() != 'arm64'):
        raise ValueError('Run this build on Linux or an arm64 Mac.')
    if args.sysroot:
        raise ValueError('--sysroot is for Linux builds only.')
    if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
        raise ValueError('Use a simple build label, not a path.')
    cef = (args.cef or args.libs / 'aarch64/cef-macos').resolve()
    framework = cef / 'Chromium Embedded Framework.framework'
    for path in (framework, cef / 'archive.json', cef / 'CMakeLists.txt'):
        if not path.exists():
            raise ValueError(f'Missing source-built CEF component: {path}')
    env = build_env(args, cef)
    env.setdefault('CEF_DOWNLOAD_URL', 'file:///missing-source-built-cef')
    cargo = ['cargo', 'build', '--locked']
    if cross:
        if not (env.get('SDKROOT') and Path(env['SDKROOT']).is_dir() and shutil.which('rcodesign')):
            raise ValueError('Cross-building macOS requires SDKROOT and rcodesign.')
        target = 'aarch64-apple-darwin'
        cargo += ['--target', target]
        for key, value in dict(
            MACOSX_DEPLOYMENT_TARGET='13.0', CARGO_TARGET_AARCH64_APPLE_DARWIN_LINKER='/usr/bin/clang',
            CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS='-C link-arg=--target=arm64-apple-macos13.0 -C link-arg=-fuse-ld=lld',
            CC_aarch64_apple_darwin='/usr/bin/clang', CXX_aarch64_apple_darwin='/usr/bin/clang++',
            CMAKE_TOOLCHAIN_FILE_aarch64_apple_darwin=str(ROOT / 'installer/macos-cross.cmake'),
        ).items():
            env.setdefault(key, value)
    if args.offline:
        cargo.append('--offline')
    if args.release:
        cargo.append('--release')
    defaults = ['--no-default-features'] if args.no_default_features else []
    run(*cargo, '-p', 'nightmarecatcher', *defaults,
        *(['--features', args.features] if args.features else []), env=env)
    hub_features = ','.join(filter(None, ['desktop', args.hub_features]))
    run(*cargo, '-p', 'byold', '--bin', 'byold', *defaults, '--features', hub_features, env=env)
    target_dir = Path(env.get('CARGO_TARGET_DIR', ROOT / 'target'))
    if not target_dir.is_absolute():
        target_dir = ROOT / target_dir
    binaries = (target_dir / target if cross else target_dir) / ('release' if args.release else 'debug')
    versions = {name: tomllib.loads((ROOT / name / 'Cargo.toml').read_text())['package']['version'] for name in ('client', 'hub')}
    if cross:
        client, hub = cross_macos_info(args, versions)
    else:
        client = binary_info(binaries / 'nightmarecatcher', binaries, env)
        hub = binary_info(binaries / 'byold', binaries, env)
    verify_expiry(env, client, hub)

    dist = args.dist
    app = dist / 'BYOLD.app'
    if app.exists():
        raise ValueError(f'{app} already exists; use a fresh build label.')
    hub_contents = app / 'Contents'
    (hub_contents / 'MacOS').mkdir(parents=True)
    (hub_contents / 'Resources').mkdir()
    shutil.copy2(binaries / 'byold', hub_contents / 'MacOS/BYOLD')
    write_info_plist(hub_contents, 'BYOLD', 'com.nightmarecatcher.byold', versions['hub'])
    make_icns(ROOT / 'client/ui/icon.png', hub_contents / 'Resources/icon.icns', cross)
    licenses = hub_contents / 'Resources/licenses'
    licenses.mkdir()
    for source, name in ((ROOT / 'hub/ui/ASSET-CREDITS.md', 'byold-icons.md'),
                         (ROOT / 'client/ui/ASSET-CREDITS.md', 'nightmarecatcher.md'),
                         (ROOT / 'client/ui/FONT-OUTLINE-LICENSE.txt', 'font-outline.txt'),
                         (ROOT / 'client/ui/NotoEmoji-OFL.txt', 'noto-emoji-ofl.txt'),
                         (framework.parent / 'CREDITS.html', 'cef-credits.html')):
        shutil.copy2(source, licenses / name)

    # the client and its CEF helpers. CEF finds helpers by name in Contents/Frameworks, each is a plain copy of nightmarecatcher-helper
    client_app = hub_contents / 'Helpers/NightmareCatcher.app'
    contents = client_app / 'Contents'
    (contents / 'MacOS').mkdir(parents=True)
    (contents / 'Resources').mkdir()
    shutil.copy2(binaries / 'nightmarecatcher', contents / 'MacOS/NightmareCatcher')
    write_info_plist(contents, 'NightmareCatcher', 'com.nightmarecatcher.client', versions['client'])
    shutil.copy2(hub_contents / 'Resources/icon.icns', contents / 'Resources/icon.icns')
    frameworks = contents / 'Frameworks'
    frameworks.mkdir()
    shutil.copytree(framework, frameworks / framework.name, symlinks=True)
    helpers = []
    for suffix in MAC_HELPERS:
        name = f'NightmareCatcher Helper{suffix}'
        helper_contents = frameworks / f'{name}.app/Contents'
        (helper_contents / 'MacOS').mkdir(parents=True)
        shutil.copy2(binaries / 'nightmarecatcher-helper', helper_contents / 'MacOS' / name)
        identifier = 'com.nightmarecatcher.client.helper' + (f'.{suffix.strip(" ()").lower()}' if suffix else '')
        write_info_plist(helper_contents, name, identifier, versions['client'], helper=True)
        helpers.append(helper_contents.parent)

    # ad-hoc signatures, inside out: a nested bundle has to be signed before whatever contains it
    if cross:
        run('rcodesign', 'sign', app)
        for path in (hub_contents / 'MacOS/BYOLD', contents / 'MacOS/NightmareCatcher',
                     frameworks / framework.name / 'Chromium Embedded Framework',
                     *(helper / 'Contents/MacOS' / helper.stem for helper in helpers)):
            verify_macos_adhoc(path)
    else:
        for path in (frameworks / framework.name, *helpers, client_app, app):
            run('codesign', '--force', '--sign', '-', path)
        run('codesign', '--verify', '--deep', '--strict', app)

    flags = set(client['flags']) | set(hub['flags'])
    manifest = dict(format=1, build=args.label, platform='macos', architecture='aarch64',
                    client_version=client['version'], hub_version=hub['version'],
                    client_build=client, hub_build=hub, variation='reference',
                    debug='debug' in flags, tracy='tracy' in flags,
                    hub='BYOLD.app/Contents/MacOS/BYOLD',
                    client='BYOLD.app/Contents/Helpers/NightmareCatcher.app/Contents/MacOS/NightmareCatcher')
    archive = dist / 'reference-macos-aarch64.zip'
    mac_bundle(archive, app, manifest)
    if args.install:
        return install_local(args, cargo, binaries, archive, env)
    run(*cargo, '-p', 'adderall', '--bin', 'adderall', env=dict(env, ADDERALL_BUNDLE=str(archive)))
    installer_app = dist / 'Adderall.app'
    installer_contents = installer_app / 'Contents'
    (installer_contents / 'MacOS').mkdir(parents=True, exist_ok=True)
    (installer_contents / 'Resources').mkdir(exist_ok=True)
    installer = installer_contents / 'MacOS/Adderall'
    shutil.copy2(binaries / 'adderall', installer)
    shutil.copy2(hub_contents / 'Resources/icon.icns', installer_contents / 'Resources/icon.icns')
    version = tomllib.loads((ROOT / 'installer/Cargo.toml').read_text())['package']['version']
    write_info_plist(installer_contents, 'Adderall', 'com.nightmarecatcher.adderall', version)
    installer_zip = dist / 'Adderall-macos-aarch64.zip'
    if cross:
        run('rcodesign', 'sign', installer_app)
        verify_macos_adhoc(installer)
        verify_embedded_archive(installer, archive)
        mac_bundle(installer_zip, installer_app)
    else:
        run('codesign', '--force', '--sign', '-', installer_app)
        run('codesign', '--verify', '--strict', installer_app)
        if inspect_binary(installer, '--inspect', env) != manifest:
            raise ValueError('Adderall did not embed this macOS bundle')
        run('ditto', '-c', '-k', '--keepParent', installer_app, installer_zip)
    (dist / 'SHA256SUMS').write_text(''.join(f'{digest(path)}  {path.name}\n' for path in (installer_zip, archive)))
    print(f'Built {installer_zip}\nClient: {client["version"]}\nHub: {hub["version"]}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    host = {'win32': 'windows', 'darwin': 'macos'}.get(sys.platform, 'linux')
    parser.add_argument('label', help='build ID and output folder under dist/ when packaging')
    parser.add_argument('--install', action='store_true', help='install locally through Adderall and remove older installed builds')
    parser.add_argument('--keep-old', action='store_true', help='keep older installed builds with --install')
    parser.add_argument('--target', choices=('linux', 'windows', 'macos'),
                        default=host)
    parser.add_argument('--sysroot', type=Path, help='optional glibc headers/libraries root for compatibility builds')
    parser.add_argument('--libs', type=Path, default=ROOT / 'libs', help='precompiled libraries and packaging tools')
    parser.add_argument('--cef', type=Path, help='path to a source-built CEF distribution')
    parser.add_argument('--features', default='', help='additional client Cargo features, e.g. tracy or rc2,debug,tracy')
    parser.add_argument('--hub-features', default='', help='additional hub Cargo features')
    parser.add_argument('--no-default-features', action='store_true', help='disable client/hub default features; desktop hub support is retained')
    parser.add_argument('--release', action=argparse.BooleanOptionalAction, default=True, help='use Cargo release profile (--no-release for dev); flags still come only from features')
    parser.add_argument('--offline', action='store_true', help='require dependencies already in the Cargo cache')
    parser.add_argument('--nottester', action='store_true', help='build for NC_BUILDS_PUBLIC with a one-month expiry')
    args = parser.parse_args()
    try:
        if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
            raise ValueError('Use a simple build label, not a path.')
        if args.keep_old and not args.install:
            parser.error('--keep-old requires --install')
        if args.install and args.target != host:
            parser.error('--install requires a native build')
        args.dist = ROOT / 'dist' / args.label
        args.expires = None
        public = args.nottester or any('nottester' in features.split(',') for features in (args.features, args.hub_features))
        if public and args.target == 'windows':
            parser.exit(1, '\x1b[31mNo.\x1b[0m\n')
        if public:
            metadata = public_metadata(args)
            last_day = datetime.strptime(metadata['expires'], '%Y-%m-%d').replace(tzinfo=timezone.utc)
            args.expires = int((last_day + timedelta(days=1)).timestamp())
            args.features = ','.join(filter(None, [args.features, 'nottester']))
            args.hub_features = ','.join(filter(None, [args.hub_features, 'nottester']))
            if not args.install:
                args.dist.mkdir(parents=True, exist_ok=True)
                (args.dist / 'meta.json').write_text(json.dumps(metadata, indent=2) + '\n')
        builder = {'linux': build, 'windows': build_windows, 'macos': build_macos}[args.target]
        if args.install:
            with tempfile.TemporaryDirectory(prefix='byold-') as temporary:
                args.dist = Path(temporary)
                builder(args)
        else:
            builder(args)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'Build failed: {error}\n')


if __name__ == '__main__':
    main()
