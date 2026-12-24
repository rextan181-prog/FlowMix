"""Build FlowMix's OPRA by Roon index (CC BY-SA 4.0; see docs/autoeq-sources.md)."""

import argparse
from collections import Counter
import gzip
import hashlib
import io
import json
from pathlib import Path
from urllib.request import urlopen


REV = '0b88ecd4e2bef7cf69fd5d50f1d06fb586c10865'
URL = f'https://raw.githubusercontent.com/opra-project/OPRA/{REV}/dist/database_v1.jsonl'
SHA256 = '5c4cf9e2f71c696bf4fc5b4d1a46c57f31c6d0041552c2146fcd1413596fd210'
OUTPUT = Path(__file__).resolve().parents[1] / 'src-tauri/resources/autoeq_index.json.gz'
TYPES = {'peak_dip': 'PK', 'low_shelf': 'LSC', 'high_shelf': 'HSC'}
AUTHORS = ('oratory1990', 'Rtings/AutoEQ')


def source(path):
    if path:
        raw = path.read_bytes()
    else:
        with urlopen(URL, timeout=60) as response:
            raw = response.read()
    digest = hashlib.sha256(raw).hexdigest()
    if digest != SHA256:
        raise SystemExit(f'OPRA SHA-256 mismatch: {digest}; expected {SHA256}')
    return raw


def in_range(value, low, high):
    return type(value) in (int, float) and low <= value <= high


def convert(eq):
    params = eq['parameters']
    if eq['type'] != 'parametric_eq' or set(params) != {'gain_db', 'bands'}:
        raise ValueError('unsupported parameters')
    if not in_range(params['gain_db'], -48, 0):
        raise ValueError('preamp')
    if not 1 <= len(params['bands']) <= 32:
        raise ValueError('band count')
    bands = []
    for band in params['bands']:
        kind = band['type']
        if kind not in TYPES:
            raise ValueError(kind)
        if set(band) != {'type', 'frequency', 'gain_db', 'q'}:
            raise ValueError('unsupported band parameters')
        for key, low, high in [('frequency', 10, 22000), ('gain_db', -24, 24), ('q', 0.1, 20)]:
            if not in_range(band[key], low, high):
                raise ValueError(key)
        bands.append([TYPES[kind], band['frequency'], band['gain_db'], band['q']])
    return {'author': eq['author'], 'details': eq['details'],
            'preamp': params['gain_db'], 'bands': bands}


def priority(preset):
    details = preset['details']
    if preset['author'] == 'oratory1990' and details == 'Harman Target':
        rank = 0
    elif preset['author'] == 'Rtings/AutoEQ' and details.split(' • ')[0] == 'Target_Rtings_com':
        rank = 1
    elif '•' not in details:
        rank = 2
    else:
        rank = 3
    return rank, -len(preset['bands']), details.casefold(), preset['author']


def build(raw):
    vendors, products, equations = {}, {}, []
    excluded, included = Counter(), Counter()
    for line in io.BytesIO(raw):
        row = json.loads(line)
        data = row['data']
        if row['type'] == 'vendor':
            vendors[row['id']] = data['name'].strip()
        elif row['type'] == 'product':
            products[row['id']] = data
        elif row['type'] == 'eq':
            if data['author'] in AUTHORS:
                equations.append(data)
            else:
                excluded[data['author']] += 1

    # OPRA can list multiple product IDs under the same display name.
    catalog, by_id, display_names = {}, {}, {}
    for identifier, product in products.items():
        vendor = vendors[product['vendor_id']]
        name = product['name'].strip()
        if not name.casefold().startswith(vendor.casefold()):
            name = f'{vendor} {name}'
        display_name = display_names.setdefault(name.casefold(), name)
        by_id[identifier] = catalog.setdefault(display_name, [])
    for eq in equations:
        try:
            preset = convert(eq)
        except ValueError as error:
            excluded[f"{eq['author']}: {error}"] += 1
            continue
        by_id[eq['product_id']].append(preset)
        included[eq['author']] += 1

    print(f'{len(vendors)} vendors, {len(products)} products, {len(catalog)} names, '
          f'{sum(bool(p) for p in catalog.values())} with presets')
    print('Included:', dict(included), 'Excluded:', dict(excluded))
    return [{'name': name, 'presets': sorted(catalog[name], key=priority)}
            for name in sorted(catalog, key=lambda s: (s.casefold(), s))]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--input', type=Path, help='Local database_v1.jsonl (default: download pinned revision)')
    args = parser.parse_args()
    index = build(source(args.input))
    payload = json.dumps(index, ensure_ascii=False, allow_nan=False, separators=(',', ':')).encode('utf-8')
    buffer = io.BytesIO()
    with gzip.GzipFile(filename='', mode='wb', fileobj=buffer, compresslevel=9, mtime=0) as archive:
        archive.write(payload)
    result = buffer.getvalue()
    OUTPUT.parent.mkdir(parents=True, exist_ok=True)
    OUTPUT.write_bytes(result)
    print(f'{len(result)} bytes, SHA-256: {hashlib.sha256(result).hexdigest()}')


if __name__ == '__main__':
    main()
