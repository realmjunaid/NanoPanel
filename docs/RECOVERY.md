# Recovery

## Locked out (lost password or phone)
Over SSH on the server:

```bash
sudo -u nanopanel nanopanel reset-admin
```

This prints a new random password, turns 2FA off and signs out all sessions.
Sign in, change the password, and turn 2FA on again. The reset is written to
the audit log.

## Panel does not start
```bash
sudo systemctl status nanopanel nanopanel-agent
sudo journalctl -u nanopanel -u nanopanel-agent -n 100
```
Common causes: `config.toml` typo (the error names the line), master key with
wrong permissions (`sudo chmod 600 /var/lib/nanopanel/master.key`), TLS files
missing (re-run the installer; it keeps existing config and data).

## Keys you must keep off the server
| Item | Where | Why |
| --- | --- | --- |
| `/var/lib/nanopanel/master.key` | copy into your password manager (base64: `sudo base64 /var/lib/nanopanel/master.key`) | decrypts stored secrets (2FA seeds, tokens) |
| Backup `age` private key (from Phase 10) | password manager only | without it, remote backups cannot be restored |

## Move everything to a new VPS
(Complete procedure arrives with remote backups in Phase 10.) Today:
1. Install NanoPanel on the new server (`make release && sudo ./scripts/install.sh`).
2. `sudo systemctl stop nanopanel`.
3. Copy `/var/lib/nanopanel/nanopanel.db` and `master.key` from the old server, keep
   owner `nanopanel` and mode `0600`.
4. `sudo systemctl start nanopanel`.
