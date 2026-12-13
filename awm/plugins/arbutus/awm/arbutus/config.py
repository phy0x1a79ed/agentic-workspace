"""The backend's settings, from ``$AWM_DIR/arbutus.toml``, and the read-only credential it
names in ``clouds.yaml``. The cloud project's Ansible writes the TOML; the credential stays where
the OpenStack CLI keeps it. The member credential stays in the admin account (``admin.py``)."""

from __future__ import annotations

import os
import tomllib
from dataclasses import dataclass
from pathlib import Path

import yaml


class ConfigError(ValueError):
    pass


@dataclass(frozen=True)
class Credential:
    auth_url: str
    id: str
    secret: str
    region: str | None = None
    interface: str = "public"


@dataclass(frozen=True)
class Settings:
    #: The login account's read-only cloud, which lists.
    cloud: str = "arbutus-readonly"
    #: The server this backend runs on: listed, never stopped from here.
    host: str | None = None
    #: The defaults of a create; a create may name others.
    image: str | None = None
    flavor: str | None = None
    network: str | None = None
    key_name: str | None = None
    security_groups: tuple[str, ...] = ()
    #: Names a create refuses besides every server that exists: Terraform's planned machines.
    reserved: tuple[str, ...] = ()
    #: The ssh host that reaches the admin account, its user, the key an admin_ssh grant
    #: certifies, and the member cloud in the admin account's clouds.yaml.
    admin_host: str = "shogun-admin"
    admin_user: str = "admin"
    admin_key: str = "~/.ssh/id_ed25519_admin"
    admin_cloud: str = "arbutus"


def settings_path() -> Path:
    if os.environ.get("AWM_ARBUTUS_CONFIG"):
        return Path(os.environ["AWM_ARBUTUS_CONFIG"])
    awm_dir = os.environ.get("AWM_DIR") or str(Path.home() / "agentic_workspace" / ".awm")
    return Path(awm_dir) / "arbutus.toml"


def load_settings(path: Path | None = None) -> Settings:
    path = path or settings_path()
    try:
        raw = tomllib.loads(path.read_text())
    except FileNotFoundError:
        raise ConfigError(f"{path} is missing; the cloud project's arbutus_machines role writes it") from None
    except tomllib.TOMLDecodeError as exc:
        raise ConfigError(f"{path}: {exc}") from None
    known = {f for f in Settings.__dataclass_fields__}
    if unknown := sorted(set(raw) - known):
        raise ConfigError(f"{path}: unknown settings {', '.join(unknown)}")
    tuples = {"security_groups", "reserved"}
    return Settings(**{k: tuple(v) if k in tuples else v for k, v in raw.items()})


def clouds_paths() -> list[Path]:
    """Where the OpenStack CLI looks for ``clouds.yaml``, in its order."""
    if os.environ.get("OS_CLIENT_CONFIG_FILE"):
        return [Path(os.environ["OS_CLIENT_CONFIG_FILE"])]
    return [Path.cwd() / "clouds.yaml", Path.home() / ".config" / "openstack" / "clouds.yaml",
            Path("/etc/openstack/clouds.yaml")]


def credential(cloud: str, paths: list[Path] | None = None) -> Credential:
    for path in paths or clouds_paths():
        if not path.is_file():
            continue
        entry = ((yaml.safe_load(path.read_text()) or {}).get("clouds") or {}).get(cloud)
        if entry is None:
            continue
        auth = entry.get("auth") or {}
        if entry.get("auth_type") != "v3applicationcredential" or not auth.get("application_credential_id"):
            raise ConfigError(f"cloud {cloud!r} in {path} is not an application credential")
        return Credential(auth_url=str(auth["auth_url"]), id=str(auth["application_credential_id"]),
                          secret=str(auth["application_credential_secret"]),
                          region=entry.get("region_name"), interface=entry.get("interface", "public"))
    raise ConfigError(f"no cloud {cloud!r} in {', '.join(map(str, paths or clouds_paths()))}")
