#!/usr/bin/env python3
"""What a Tailwind project ships against its ccss port (tools/tailwind-port.mjs): CSS plus class
strings, minified by esbuild, then gzip -9 and brotli 11.

  Tailwind   its build for the utilities the port found (tailwind.css), and each class list as
             the project writes it
  ccss       the shared sheet (the same build without the converted utilities) plus ccss's
             production CSS, as one file; each class list as the ccss class's production string
             with the tokens the port kept as written

Class strings are counted per place they're written (occurrences.json), joined by newlines in
path order, and also once per distinct string. The JS around them (the markup, tv() and
tailwind-merge on one side, ccss's runtime on the other) isn't counted.

usage: python3 -I tools/tailwind-size.py --port <tailwind-port's --out> --ccss <bin> --esbuild <bin>
           [--deployed <the project's shipped stylesheet>]
"""
import argparse, datetime, gzip, importlib.util, json, os, platform, re, subprocess, sys

import brotli

HERE = os.path.dirname(os.path.abspath(__file__))
_spec = importlib.util.spec_from_file_location('cascade_check', os.path.join(HERE, 'cascade-check.py'))
cc = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(cc)


def gz(s):
    return len(gzip.compress(s.encode(), 9, mtime=0))


def br(s):
    return len(brotli.compress(s.encode(), quality=11))


def minify(esbuild, css):
    r = subprocess.run([esbuild, '--minify', '--loader=css', '--log-level=error'], input=css,
                       capture_output=True, text=True)
    if r.returncode:
        sys.exit(f'esbuild failed: {r.stderr[:400]}')
    return r.stdout


def strings_of(prod, files):
    """Each production class's string, by class name."""
    out = {}
    for f in files:
        ts = open(os.path.join(prod, f[:-len('.ccss')]) + '.ts').read()
        for name, s in re.findall(r'export const (\w+)Styles\s*=\s*"([^"]*)"', ts):
            out[name] = s
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument('--port', required=True)
    ap.add_argument('--ccss', required=True)
    ap.add_argument('--esbuild', required=True)
    ap.add_argument('--deployed')
    a = ap.parse_args()
    port = os.path.abspath(a.port)
    esbuild = os.path.abspath(a.esbuild)
    src = os.path.join(port, 'port', 'src')
    prod = os.path.join(port, 'port', 'prod')
    files = cc.build(os.path.abspath(a.ccss), src, prod, dev=False)
    ccss_css = cc.bundled(cc.css_files(prod, files))
    shared = open(os.path.join(port, 'shared.css')).read()
    tw = minify(esbuild, open(os.path.join(port, 'tailwind.css')).read())
    shared_min = minify(esbuild, shared)
    ccss_min = minify(esbuild, ccss_css)
    both = minify(esbuild, shared + '\n' + ccss_css)

    occ = json.load(open(os.path.join(port, 'occurrences.json')))
    by_class = strings_of(prod, files)
    tw_strs, cc_strs = [], []
    for o in occ:
        tw_strs.append(' '.join(o['text'].split()))
        cc_strs.append(' '.join(([by_class[o['list']]] if o['list'] else []) + o['kept']))
    rows = {}

    def row(name, css, strs):
        s = '\n'.join(strs)
        rows[name] = {'css_min': len(css), 'css_gz': gz(css), 'css_br': br(css), 'strings_raw': len(s),
                      'strings_gz': gz(s), 'strings_br': br(s), 'total_gz': gz(css) + gz(s),
                      'total_br': br(css) + br(s)}

    row('Tailwind', tw, tw_strs)
    row('ccss', both, cc_strs)
    row('Tailwind, each string once', tw, sorted(set(tw_strs)))
    row('ccss, each string once', both, sorted(set(cc_strs)))
    parts = {'shared sheet': {'min': len(shared_min), 'gz': gz(shared_min), 'br': br(shared_min)},
             "ccss's own CSS": {'min': len(ccss_min), 'gz': gz(ccss_min), 'br': br(ccss_min)}}
    if a.deployed:
        d = open(a.deployed).read()
        parts['deployed stylesheet'] = {'min': len(d), 'gz': gz(d), 'br': br(d)}
    meta = {'date': datetime.datetime.now().astimezone().isoformat(timespec='seconds'),
            'machine': platform.node(), 'ccss': os.path.abspath(a.ccss),
            'ccss_sha256': cc.sh(['sha256sum', os.path.abspath(a.ccss)]).split()[0],
            'esbuild': cc.sh([esbuild, '--version']).strip(),
            'commit': subprocess.run(['git', 'describe', '--always', '--dirty'], capture_output=True,
                                     text=True, cwd=HERE).stdout.strip(),
            'port': port, 'ccss_files': len(files), 'occurrences': len(occ),
            'distinct_ccss_strings': len(set(cc_strs)), 'distinct_tailwind_strings': len(set(tw_strs))}
    json.dump({'meta': meta, 'rows': rows, 'parts': parts}, open(os.path.join(port, 'size.json'), 'w'), indent=1)
    print(f"tailwind-size {meta['date']} {meta['machine']}, harness at {meta['commit']}, ccss {meta['ccss_sha256'][:12]},"
          f" esbuild {meta['esbuild']}")
    print(f"{len(files)} ccss files, {len(occ)} class lists as written ({meta['distinct_tailwind_strings']} distinct;"
          f" {meta['distinct_ccss_strings']} distinct ccss strings)")
    print(f"{'':28} {'CSS min':>9} {'CSS gz':>8} {'CSS br':>8} {'str gz':>7} {'str br':>7} {'total gz':>9} {'total br':>9}")
    for k, r in rows.items():
        print(f"{k:28} {r['css_min']:>9,} {r['css_gz']:>8,} {r['css_br']:>8,} {r['strings_gz']:>7,} {r['strings_br']:>7,}"
              f" {r['total_gz']:>9,} {r['total_br']:>9,}")
    for k, p in parts.items():
        print(f"  {k:26} {p['min']:>9,} {p['gz']:>8,} {p['br']:>8,}")
    t, c = rows['Tailwind'], rows['ccss']
    print(f"ccss against Tailwind: {(c['total_gz'] - t['total_gz']) / t['total_gz']:+.1%} gzip,"
          f" {(c['total_br'] - t['total_br']) / t['total_br']:+.1%} brotli")


if __name__ == '__main__':
    main()
