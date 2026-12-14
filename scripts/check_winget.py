import argparse
import json
import sys
from pathlib import Path

import jsonschema
import yaml


def validate_manifests(directory, schemas):
    documents = []
    errors = []
    for path in sorted(Path(directory).glob("*.yaml")):
        raw = path.read_text(encoding="utf-8")
        document = yaml.safe_load(raw)
        manifest_type = document.get("ManifestType") if isinstance(document, dict) else None
        if manifest_type not in {"version", "defaultLocale", "installer"} or document.get("ManifestVersion") != "1.12.0":
            errors.append(f"{path.name}: unsupported manifest type or schema version")
            continue
        expected_header = (
            f"# yaml-language-server: $schema=https://aka.ms/winget-manifest.{manifest_type}.1.12.0.schema.json"
        )
        if not raw.splitlines() or raw.splitlines()[0].strip() != expected_header:
            errors.append(f"{path.name}: missing required schema header '{expected_header}'")
        schema_path = Path(schemas) / f"manifest.{manifest_type}.1.12.0.json"
        schema = json.loads(schema_path.read_text(encoding="utf-8"))
        validator_type = jsonschema.validators.validator_for(schema)
        validator_type.check_schema(schema)
        validator = validator_type(schema, format_checker=jsonschema.FormatChecker())
        for error in validator.iter_errors(document):
            location = ".".join(str(part) for part in error.absolute_path)
            errors.append(f"{path.name}:{location}: {error.message}")
        documents.append(document)
    if len(documents) != 3 or {document["ManifestType"] for document in documents} != {"version", "defaultLocale", "installer"}:
        errors.append("expected exactly one version, defaultLocale and installer manifest")
    if len({(document.get("PackageIdentifier"), document.get("PackageVersion")) for document in documents}) != 1:
        errors.append("package identity or version differs between manifests")
    if errors:
        raise ValueError("\n".join(errors))


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description="Validate generated winget manifests against pinned Microsoft schemas")
    parser.add_argument("directory", type=Path)
    parser.add_argument("--schemas", type=Path, required=True)
    options = parser.parse_args()
    try:
        validate_manifests(options.directory, options.schemas)
        print("Winget manifest schema validation passed.")
    except (OSError, ValueError, yaml.YAMLError, jsonschema.SchemaError) as error:
        print(f"Winget validation failed: {error}", file=sys.stderr)
        sys.exit(1)
