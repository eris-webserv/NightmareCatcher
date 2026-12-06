#!/usr/bin/env python3
"""Build and package Adderall."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import plistlib
import re
import shlex
import shutil
import subprocess
import sys
import tempfile
import tomllib
import zipfile

ROOT = Path(__file__).resolve().parent.parent


def run(*args, env=None):
    subprocess.run([str(arg) for arg in args], cwd=ROOT, env=env, check=True)


def digest(path):
    with path.open('rb') as file:
        return hashlib.file_digest(file, 'sha256').hexdigest()


def binary_info(binary, cef, env):
    env = dict(env, LD_LIBRARY_PATH=str(cef) + os.pathsep + env.get('LD_LIBRARY_PATH', ''))
    result = subprocess.run([str(binary), '--build-info'], env=env,
                            capture_output=True, text=True, check=True, timeout=30)
    info = json.loads(result.stdout)
    if not isinstance(info['code'], str) or not isinstance(info['version'], str):
        raise ValueError(f'Invalid build code/version from {binary}')
    if not isinstance(info['flags'], list) or not all(isinstance(flag, str) for flag in info['flags']):
        raise ValueError(f'Invalid feature flags from {binary}')
    return info


def bundle(output, payload, cef, arch, label, env):
    client, hub = (binary_info(payload / name, cef, env) for name in ('nightmarecatcher', 'byold'))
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


def build(args):
    arch = {'arm64': 'aarch64', 'amd64': 'x86_64'}.get(platform.machine(), platform.machine())
    if sys.platform != 'linux' or arch not in ('x86_64', 'aarch64'):
        raise ValueError('Run this build on Linux x86_64 or aarch64.')
    if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
        raise ValueError('Use a simple build label, not a path.')
    target = f'{arch}-unknown-linux-gnu'
    libraries = args.libs.resolve() / arch
    cef = libraries / 'cef'
    tool = libraries / 'appimagetool.AppImage'
    for path in (cef / 'libcef.so', cef / 'archive.json', tool):
        if not path.is_file():
            raise ValueError(f'Missing {path}. Populate libs/ first (git lfs pull for a clone).')
    env = dict(os.environ, CEF_PATH=str(cef))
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
        if library_dir is None:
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
    dist = ROOT / 'dist' / args.label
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
    for path in (binaries / 'nightmarecatcher', binaries / 'nightmarecatcher-helper', binaries / 'byold', installer, cef / 'libcef.so'):
        symbols = subprocess.check_output(['objdump', '-T', str(path)], text=True)
        versions = re.findall(r'GLIBC_(\d+(?:\.\d+)+)', symbols)
        floor = max(versions, key=lambda version: tuple(map(int, version.split('.'))), default='unknown')
        print(f'{path.name}: highest imported GLIBC_{floor}', flush=True)
    print(f'Verified {appimage}\nClient: {manifest["client_version"]}\nHub: {manifest["hub_version"]}', flush=True)


def build_windows(args):
    if platform.machine().lower() not in ('amd64', 'x86_64'):
        raise ValueError('Run this build on Windows x86_64.')
    if args.sysroot:
        raise ValueError('--sysroot is for Linux builds only.')
    if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
        raise ValueError('Use a simple build label, not a path.')
    env = dict(os.environ)
    env.setdefault('CARGO_INCREMENTAL', '0')
    # no --target on purpose: it makes the target path longer and cef-dll-sys's cmake build then hits the 260 char path limit
    cargo = ['cargo', 'build', '--locked']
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
    # cef-dll-sys drops the CEF runtime files next to the built exes
    binaries = target_dir / ('release' if args.release else 'debug')
    cef_sources = [binaries, *sorted((ROOT / 'libs/x86_64/cef').glob('*/cef_windows_x86_64'))]
    required = ['libcef.dll', 'chrome_elf.dll', 'icudtl.dat', 'resources.pak', 'chrome_100_percent.pak',
                'chrome_200_percent.pak', 'v8_context_snapshot.bin', 'locales']
    optional = ['d3dcompiler_47.dll', 'dxcompiler.dll', 'dxil.dll', 'vk_swiftshader.dll', 'vk_swiftshader_icd.json',
                'vulkan-1.dll', 'CREDITS.html', 'LICENSE.txt']
    files = [(binaries / 'byold.exe', 'bin/byold.exe'), (binaries / 'nightmarecatcher.exe', 'client/nightmarecatcher.exe'),
             (binaries / 'nightmarecatcher-helper.exe', 'client/nightmarecatcher-helper.exe'),
             (ROOT / 'hub/ui/ASSET-CREDITS.md', 'licenses/byold-icons.md'),
             (ROOT / 'client/ui/ASSET-CREDITS.md', 'licenses/nightmarecatcher.md'),
             (ROOT / 'client/ui/FONT-OUTLINE-LICENSE.txt', 'licenses/font-outline.txt'),
             (ROOT / 'client/ui/NotoEmoji-OFL.txt', 'licenses/noto-emoji-ofl.txt')]
    for name in required + optional:
        source = next((folder / name for folder in cef_sources if (folder / name).exists()), None)
        if source is None:
            if name in required:
                raise ValueError(f'Missing CEF runtime component {name} in {binaries}')
            continue
        if source.is_dir():
            files += [(path, f'client/{name}/{path.relative_to(source).as_posix()}')
                      for path in sorted(source.rglob('*')) if path.is_file()]
        else:
            files.append((source, f'client/{name}'))
    libcef = next(source for source, destination in files if destination == 'client/libcef.dll')
    # release builds don't get libcef.dll copied next to the exe, so let the loader find it on PATH
    cef_env = dict(env, PATH=str(libcef.parent) + os.pathsep + env.get('PATH', ''))
    client = binary_info(binaries / 'nightmarecatcher.exe', binaries, cef_env)
    hub = binary_info(binaries / 'byold.exe', binaries, env)
    flags = set(client['flags']) | set(hub['flags'])
    manifest = dict(format=1, build=args.label, platform='windows', architecture='x86_64',
                    client_version=client['version'], hub_version=hub['version'],
                    client_build=client, hub_build=hub, variation='reference',
                    debug='debug' in flags, tracy='tracy' in flags,
                    hub='bin/byold.exe', client='client/nightmarecatcher.exe')
    dist = ROOT / 'dist' / args.label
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
    run(*cargo, '-p', 'adderall', '--bin', 'adderall', env=dict(env, ADDERALL_BUNDLE=str(archive)))
    installer = dist / 'Adderall-windows-x86_64.exe'
    shutil.copy2(binaries / 'adderall.exe', installer)
    for exe in (binaries / 'byold.exe', binaries / 'nightmarecatcher.exe', binaries / 'nightmarecatcher-helper.exe', installer):
        if b'vcruntime140' in exe.read_bytes().lower():
            raise ValueError(f'{exe.name} still imports the VC++ runtime DLL, a clean Windows would not have it')
    embedded = json.loads(subprocess.run([str(installer), '--inspect'], capture_output=True, text=True,
                                         check=True, timeout=30).stdout)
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
                CFBundleVersion=version, CFBundleShortVersionString=version, LSMinimumSystemVersion='11.0',
                NSHighResolutionCapable=True, LSEnvironment=dict(MallocNanoZone='0'))
    if helper:
        info['LSUIElement'] = '1'
    else:
        info['CFBundleIconFile'] = 'icon.icns'
    with (contents / 'Info.plist').open('wb') as file:
        plistlib.dump(info, file)


def make_icns(png, output):
    with tempfile.TemporaryDirectory() as scratch:
        iconset = Path(scratch) / 'icon.iconset'
        iconset.mkdir()
        for size in (16, 32, 128, 256):
            for scale in (1, 2):
                if size * scale <= 256:
                    suffix = '@2x' if scale == 2 else ''
                    run('sips', '-z', size * scale, size * scale, png, '--out', iconset / f'icon_{size}x{size}{suffix}.png')
        run('iconutil', '-c', 'icns', iconset, '-o', output)


def build_macos(args):
    if platform.machine() != 'arm64':
        raise ValueError('Run this build on an arm64 Mac.')
    if args.sysroot:
        raise ValueError('--sysroot is for Linux builds only.')
    if not re.fullmatch(r'[A-Za-z0-9_.-]{1,128}', args.label) or args.label in ('.', '..'):
        raise ValueError('Use a simple build label, not a path.')
    # libs/ only has Linux CEF; cef-dll-sys downloads the stock mac build into CEF_PATH when it's missing
    env = dict(os.environ)
    env.setdefault('CEF_PATH', str(ROOT / 'target/cef'))
    cargo = ['cargo', 'build', '--locked']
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
    binaries = target_dir / ('release' if args.release else 'debug')
    framework = next(Path(env['CEF_PATH']).glob('*/cef_macos_aarch64/Chromium Embedded Framework.framework'), None)
    if framework is None:
        raise ValueError(f'No Chromium Embedded Framework.framework under {env["CEF_PATH"]}')
    client = binary_info(binaries / 'nightmarecatcher', binaries, env)
    hub = binary_info(binaries / 'byold', binaries, env)
    versions = {name: tomllib.loads((ROOT / name / 'Cargo.toml').read_text())['package']['version'] for name in ('client', 'hub')}

    dist = ROOT / 'dist' / args.label
    app = dist / 'BYOLD.app'
    if app.exists():
        shutil.rmtree(app)
    hub_contents = app / 'Contents'
    (hub_contents / 'MacOS').mkdir(parents=True)
    (hub_contents / 'Resources').mkdir()
    shutil.copy2(binaries / 'byold', hub_contents / 'MacOS/BYOLD')
    write_info_plist(hub_contents, 'BYOLD', 'com.nightmarecatcher.byold', versions['hub'])
    make_icns(ROOT / 'client/ui/icon.png', hub_contents / 'Resources/icon.icns')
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
    for path in (frameworks / framework.name, *helpers, client_app, app):
        run('codesign', '--force', '--sign', '-', path)
    run('codesign', '--verify', '--deep', '--strict', app)

    archive = dist / 'BYOLD-macos-aarch64.zip'
    archive.unlink(missing_ok=True)
    run('ditto', '-c', '-k', '--keepParent', app, archive)
    (dist / 'SHA256SUMS').write_text(f'{digest(archive)}  {archive.name}\n')
    print(f'Built {app}\nClient: {client["version"]}\nHub: {hub["version"]}', flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('label', help='output folder under dist/')
    parser.add_argument('--sysroot', type=Path, help='optional glibc headers/libraries root for compatibility builds')
    parser.add_argument('--libs', type=Path, default=ROOT / 'libs', help='precompiled libraries and packaging tools')
    parser.add_argument('--features', default='', help='additional client Cargo features, e.g. tracy or rc2,debug,tracy')
    parser.add_argument('--hub-features', default='', help='additional hub Cargo features')
    parser.add_argument('--no-default-features', action='store_true', help='disable client/hub default features; desktop hub support is retained')
    parser.add_argument('--release', action=argparse.BooleanOptionalAction, default=True, help='use Cargo release profile (--no-release for dev); flags still come only from features')
    parser.add_argument('--offline', action='store_true', help='require dependencies already in the Cargo cache')
    args = parser.parse_args()
    try:
        {'win32': build_windows, 'darwin': build_macos}.get(sys.platform, build)(args)
    except (ValueError, OSError, subprocess.CalledProcessError) as error:
        parser.exit(1, f'Build failed: {error}\n')


if __name__ == '__main__':
    main()
