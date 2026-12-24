# Catalog exchange format v1

Tools can exchange entry metadata with the [v1 schema](catalog-v1.schema.json), written in
[JSON Schema Draft 2020-12](https://json-schema.org/draft/2020-12). Each document describes one
root archive and may contain a subset of its entries.

## Entry identity

Compare entries by the pair `(archive_id, path)`. Producers must agree on an `archive_id` for
the same root archive snapshot and use a different ID when the snapshot changes. A shared
manifest can assign those IDs. The optional `archive` basename is for display and may differ
between copies of the same snapshot.

Each `path` contains the zero-based entry indices from the root. In `1/0`, entry `1` is the
nested archive and entry `0` is inside it. Order in `entries` is arbitrary, and a subset can
omit parent entries. Consumers must reject duplicate paths within a document separately
from JSON Schema validation, which checks the shape of each row.

## Optional metadata

| Field | Meaning |
|---|---|
| `kind` | Producer's type label, such as `xml`, `rpf`, or `bin`. Readers can preserve unfamiliar labels. |
| `stored`, `inflated` | Stored size and decoded payload size in bytes. Omit a size when unknown. The maximum is the largest integer JavaScript represents safely. |
| `name_hashes` | File name hashes by algorithm. Use `0x` followed by 8 lowercase hex digits for `joaat32` or 16 for `murmur3_x64_128_low64`. An all-zero value is distinct from an omitted hash. |
| `name`, `evidence` | Name accepted by the producer and its optional source. A name can be supplied without a hash. |
| `candidates` | Possible names with optional evidence. Keep these as suggestions when comparing catalogs. |

Use omitted fields for unavailable metadata. A hash or a candidate can help identify a name
but may match more than one entry. Readers select the schema with `schema_version` and reject
versions they do not support.

## Mapping Forge9's current JSON

`catalog --json` emits a bare array. To exchange it, group rows by root archive and emit a
v1 document for each one. Supply `archive_id` from the agreed snapshot mapping, preferably
processing each input archive separately so equal basenames stay distinct. Copy `path`,
`kind`, `stored` and `inflated`, when known. Move a non-null `hash` to `name_hashes.joaat32`.
Copy non-null names and their evidence, and keep each candidate's name and evidence.
The exchange document derives identity from the archive and path, and name resolution from
the name and candidates. The legacy `id`, `status` and candidate `confidence` fields are
omitted. Forge9's CLI still emits the legacy layout.

## Synthetic examples

[Complete catalog](../examples/catalog/complete.json) has a resolved name, a nested candidate,
and an unnamed entry. [Partial catalog](../examples/catalog/partial.json) represents a second
producer. Both catalogs share `synthetic:demo-v1` and paths `0` and `1/0`, even though their
display basenames differ. For `1/0`, one producer has a candidate and the other has accepted it.

Run this from the repository root to validate both examples and check their shared identities.

```sh
uv run --no-project --with 'jsonschema==4.25.1' python - <<'PY'
import json
from pathlib import Path

from jsonschema import Draft202012Validator

schema = json.loads(Path("docs/catalog-v1.schema.json").read_text())
Draft202012Validator.check_schema(schema)
validator = Draft202012Validator(schema)
key_sets = []
for path in sorted(Path("examples/catalog").glob("*.json")):
    catalog = json.loads(path.read_text())
    validator.validate(catalog)
    keys = {(catalog["archive_id"], entry["path"]) for entry in catalog["entries"]}
    assert len(keys) == len(catalog["entries"]), f"Duplicate path in {path}"
    key_sets.append(keys)
    print(f"Valid: {path}")

complete, partial = key_sets
assert complete & partial == {("synthetic:demo-v1", "0"), ("synthetic:demo-v1", "1/0")}
print("Both catalogs agree on the two shared entry identities.")
PY
```
