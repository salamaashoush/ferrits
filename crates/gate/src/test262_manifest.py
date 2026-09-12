import json
import pathlib
import sys

root = pathlib.Path(sys.argv[1]).resolve()
sys.path.insert(0, str(root / "tools" / "packaging"))
from parseTestRecord import parseTestRecord

records = []
fixtures = 0
for path in sorted((root / "test").rglob("*.js")):
    if "_FIXTURE" in path.name:
        fixtures += 1
        continue
    errors = []
    source = path.read_bytes().decode("utf-8")
    data = parseTestRecord(source, str(path), errors.append)
    records.append({
        "path": path.relative_to(root / "test").as_posix(),
        "flags": data.get("flags", []),
        "includes": data.get("includes", []),
        "features": data.get("features", []),
        "negative": data.get("negative"),
        "esid": data.get("esid"),
        "locale": data.get("locale", []),
        "metadata_diagnostics": errors,
    })
print(json.dumps({"tests": records, "fixtures": fixtures}))
