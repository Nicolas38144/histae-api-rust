#!/usr/bin/env python3
"""Create the RustFS root credentials once, outside the application environment."""

import argparse
import errno
import os
import re
import secrets
import stat
import tempfile
from pathlib import Path


def private_directory(path):
    return (
        path.is_dir()
        and not path.is_symlink()
        and stat.S_IMODE(path.stat().st_mode) & 0o077 == 0
    )


def validate(path, pattern):
    mode = stat.S_IMODE(path.stat().st_mode)
    return (
        path.is_file()
        and not path.is_symlink()
        and not mode & ~0o644
        and bool(mode & 0o004)
        and re.fullmatch(pattern, path.read_text().strip()) is not None
    )


def prepare(directory, check):
    if not directory.exists() and not check:
        directory.mkdir(mode=0o700)
    if not private_directory(directory):
        raise ValueError('A private .secrets directory is required.')
    target = directory / 'rustfs'
    if not target.exists() and not target.is_symlink() and not check:
        # Publish the pair together, so a failed run cannot rotate half an existing pair.
        with tempfile.TemporaryDirectory(prefix='.rustfs-', dir=directory) as work:
            pair = Path(work) / 'rustfs'
            pair.mkdir(mode=0o700)
            for name, value in (
                ('root-access-key', 'HISTAE' + secrets.token_hex(12).upper()),
                ('root-secret-key', secrets.token_hex(32)),
            ):
                with (pair / name).open('x') as output:
                    output.write(value + '\n')
                    output.flush()
                    os.fchmod(output.fileno(), 0o444)
                    os.fsync(output.fileno())
            try:
                pair.rename(target)
            except OSError as error:
                if error.errno not in (errno.EEXIST, errno.ENOTEMPTY):
                    raise
    if not private_directory(target) or not (
        validate(target / 'root-access-key', r'[A-Z0-9]{16,64}')
        and validate(target / 'root-secret-key', r'[a-f0-9]{64}')
    ):
        raise ValueError('RustFS root credentials are incomplete or have invalid permissions.')


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('directory', type=Path)
    parser.add_argument('--check', action='store_true')
    args = parser.parse_args()
    try:
        prepare(args.directory, args.check)
    except ValueError as error:
        raise SystemExit(str(error)) from None
    except OSError:
        raise SystemExit('Could not read or prepare the RustFS root credentials.') from None
    print('RustFS root credential files verified.')


if __name__ == '__main__':
    main()
