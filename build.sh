#! /bin/bash

cargo +nightly-2023-10-13-x86_64-pc-windows-msvc fetch
SODIUM_WIN32_DIR="$(ls -d "$HOME"/.cargo/registry/src/*/libsodium-sys-0.2.7/msvc/Win32/Release/v142 | head -n 1)"
echo "SODIUM_WIN32_DIR=$SODIUM_WIN32_DIR"
ls "$SODIUM_WIN32_DIR/libsodium.lib"
mkdir -p .cargo
SODIUM_WIN32_NATIVE="$(cygpath -m "$SODIUM_WIN32_DIR")"
SODIUM_WIN32_NATIVE="$SODIUM_WIN32_NATIVE" python3 - <<'PYEOF'
import os, re
native = os.environ['SODIUM_WIN32_NATIVE']
entry = f'"-L", "native={native}"'
p = '.cargo/config.toml'
s = open(p, encoding='utf-8').read() if os.path.exists(p) else ''
if f'native={native}' in s:
	print('sodium Win32 -L already configured')
else:
	m = re.search(r'\[target\.i686-pc-windows-msvc\](.*?)(?=^\[|\Z)', s, re.S | re.M)
	if m:
		sec = m.group(1)
		rm = re.search(r'rustflags\s*=\s*\[(.*?)\]', sec, re.S)
		if rm:
			inner = rm.group(1).rstrip()
			sep = '' if inner.strip() == '' else ', '
			sec = sec[:rm.start(1)] + inner + sep + entry + sec[rm.end(1):]
		else:
			sec = sec + f'rustflags = [{entry}]\n'
		s = s[:m.start(1)] + sec + s[m.end(1):]
	else:
		s += f'\n[target.i686-pc-windows-msvc]\nrustflags = [{entry}]\n'
	open(p, 'w', encoding='utf-8').write(s)
	print('sodium Win32 -L injected')
PYEOF
cat .cargo/config.toml
cargo +nightly-2023-10-13-x86_64-pc-windows-msvc build --target i686-pc-windows-msvc --features inline,vram,hwcodec --release --bins