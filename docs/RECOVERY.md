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

## Move everything to a new VPS (or the old one is gone)
You need: the **recovery key** (Backups page, "Show recovery key"; starts with
`AGE-SECRET-KEY-1`) and access to the off-server storage.

1. Install NanoPanel on the new server (`make release && sudo ./scripts/install.sh`)
   and `sudo apt-get install age rclone`.
2. Download the newest panel backup from the storage: the folder
   `<prefix>/_panel/` holds `_panel-<date>-<time>-<reason>.tar.gz.age`
   (S3 console, Google Drive web, or `rclone copy`).
3. Decrypt and unpack it:
   ```bash
   printf '%s\n' 'AGE-SECRET-KEY-1...' > key.txt && chmod 600 key.txt
   age -d -i key.txt -o panel.tar.gz _panel-....tar.gz.age
   mkdir panel && tar -xzf panel.tar.gz -C panel
   ```
4. `sudo systemctl stop nanopanel`, then copy `panel/nanopanel.db` and
   `panel/master.key` to `/var/lib/nanopanel/` (owner `nanopanel`, mode 0600)
   and `panel/config.toml` to `/etc/nanopanel/` if the old one should be kept.
   `sudo systemctl start nanopanel` and sign in with the old password and 2FA.
5. The panel now knows every project and the storage settings, but the server
   has no project files yet. For each project, open it (the panel re-creates the
   Linux user and web server config on Settings, Save), then Backups, Off the
   server, Restore the newest copy. Databases come back with the files.
6. Point DNS to the new server, issue SSL again on each project's Domains tab,
   then shred `key.txt`.

Project backups can also be read by hand with the same `age -d` command: each
is a `.tar.gz` with the site folder and `np-db/<database>.sql.gz` dumps.
