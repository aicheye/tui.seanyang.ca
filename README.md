# tui.seanyang.ca

[seanyang.ca](https://seanyang.ca) over SSH: the same page, dialogs, now-playing card and Game of Life background, drawn in a terminal. Heavily inspired by <https://www.terminal.shop/>

```bash
ssh seanyang.ca
ssh tui.seanyang.ca
```

<img width="920" height="664" alt="image" src="https://github.com/user-attachments/assets/3315f01f-383a-4104-99ca-676e722884d7" />

## Controls

| Input | Action |
|---|---|
| Wheel, `↑` `↓`, `PgUp` `PgDn`, scrollbar | Scroll |
| Click, or `Tab` then `Enter` | Open a job or project, or copy a link |
| `Ctrl`+`Shift`+click | Open a link, in terminals that support hyperlinks |
| Drag on the background | Paint Game of Life cells |
| `c` `r` `[` `]` | Clear, regenerate, change density |
| `←` `→` | Previous or next quote, or dialog page |
| `1` to `4` | Jump to a section |
| `Esc`, `q` | Close a dialog, quit |

At 138 columns or wider, the now-playing card and Game of Life controls sit beside the page. On narrower screens the card moves into the header. Images use the Kitty graphics protocol (Ghostty, Kitty, WezTerm) and fall back to colored block characters elsewhere. Demo videos show as a still with a link.

## Deployment

This guide covers hosting the TUI on a home server while keeping normal SSH access to the machine.

The idea: move your real SSH daemon to a non-standard port, then give port 22 to the TUI container so that `ssh tui.seanyang.ca` connects directly to it.

### Prerequisites

- A machine with [Docker](https://docs.docker.com/get-docker/) installed
- An A record for `tui.seanyang.ca` pointing to the machine's public IP
- Port 22 forwarded to the machine on your router

### 1. Move Your SSH Daemon Off Port 22

Edit `/etc/ssh/sshd_config`:

```bash
Port 2200
```

Restart:

```bash
sudo systemctl restart sshd
```

> [!CAUTION]
> **Before closing your current session**, verify you can connect on the new port:
>
> ```bash
> ssh -p 2200 user@your-machine
> ```

To make this convenient, add an entry to `~/.ssh/config` on your local machine:

```bash
Host home
    HostName tui.seanyang.ca
    Port 2200
    User your-username
```

Now `ssh home` connects to your real shell.

### 2. Start the Container

```bash
git clone https://github.com/aicheye/tui.seanyang.ca.git
cd tui.seanyang.ca
docker compose up -d
```

This pulls the latest release and starts the container (add `--build` to build from source instead), mapping host port `22` → container port `2222`, so visitors running `ssh tui.seanyang.ca` hit the TUI.

### 3. Verify

From another machine:

```bash
# Should open the TUI
ssh tui.seanyang.ca

# Should open your real shell
ssh -p 2200 tui.seanyang.ca
```

---

## Releases

1. Set `version` in `Cargo.toml` and merge it.
2. Tag it: `git tag v5.0.0 && git push origin v5.0.0`. This builds the binaries and Docker image, and makes a draft release.
3. Publish the draft. This deploys it to the server.

To roll back, run the Deploy workflow with an older tag. A tag like `v5.1.0-beta.1` makes a pre-release, which is not deployed.

### Deploy Key Setup

Done once, from a machine that can log in to the server. The key can only run the update command.

```bash
REPO=aicheye/tui.seanyang.ca
RUN='cd /opt/tui.seanyang.ca && sudo docker compose pull && sudo docker compose up --detach --wait'
ssh-keygen -q -t ed25519 -N '' -C tui-deploy -f tui-deploy
echo "restrict,command=\"$RUN\" $(cat tui-deploy.pub)" |
  ssh -p 2200 azureuser@tui.seanyang.ca 'cat >> ~/.ssh/authorized_keys'
gh api --silent -X PUT "repos/$REPO/environments/production"
gh secret set DEPLOY_KEY --repo "$REPO" --env production < tui-deploy
ssh-keyscan -p 2200 tui.seanyang.ca | gh secret set DEPLOY_KNOWN_HOSTS --repo "$REPO" --env production
rm tui-deploy tui-deploy.pub
```

After the first tag, make the `tui.seanyang.ca` package public in its GitHub settings so the server can pull it.

---

## Configuration

All configuration is done via environment variables:

| Variable | Default | Description |
|---|---|---|
| `SSH_PORT` | `2222` | Port the SSH server binds to (on `0.0.0.0`) inside the container |
| `SSH_HOST_KEY` | `host_key` | Path to the Ed25519 host key (generated on first run if missing). The Docker image sets this to `/data/host_key` |
| `SITE_DATA_URL` | `https://cdn.jsdelivr.net/gh/aicheye/seanyang.ca@main/public/data` | Base URL the content (jobs, projects, quotes, socials, adjectives) is fetched from. Pictures come from `assets` next to it |
| `SITE_URL` | `https://seanyang.ca` | Site whose API gives the current song and lyrics. Polled every 3 seconds while someone is connected. Vercel's firewall must let the server reach `/api/spotify`, or the card stays hidden |
| `SITE_API_KEY` | unset | Secret sent to `SITE_URL` as the `x-tui-key` header, for a Vercel firewall rule that bypasses the bot challenge. With Docker, put `SITE_API_KEY=...` in a `.env` file next to `docker-compose.yml` |
| `RUST_LOG` | `info` | Log level filter (`trace`, `debug`, `info`, `warn`, `error`) |

### Content

The page content is pulled at runtime over HTTP from `SITE_DATA_URL`. The
canonical JSON lives in the website repo under `public/data/` (the single source
of truth shared with the web frontend); it's served via jsDelivr by default,
since `seanyang.ca` itself sits behind Vercel's bot challenge which blocks
non-browser clients. Content is refreshed on each SSH connection, rate-limited to
one pull per minute. A bundled snapshot keeps the TUI fully functional if the
source is unreachable.

### Persisting the Host Key

The host key lives at `/data/host_key` inside the container. It is generated automatically on first start if the file does not exist, and the volume mount (`-v ssh-host-key:/data`) ensures it survives container restarts.

> [!IMPORTANT]
> If the host key changes, returning visitors will see an SSH host key mismatch warning.

---

## Host Deployment (without Docker)

Download the latest binary from [GitHub Releases](https://github.com/aicheye/tui.seanyang.ca/releases):

```bash
TAG=$(curl -fsSL https://api.github.com/repos/aicheye/tui.seanyang.ca/releases/latest \
  | grep '"tag_name"' | head -1 | cut -d'"' -f4)
curl -fsSL "https://github.com/aicheye/tui.seanyang.ca/releases/download/${TAG}/tui-seanyang-ca-linux-x64.zip" \
  -o tui-seanyang-ca.zip
unzip tui-seanyang-ca.zip
chmod +x tui-seanyang-ca
```

### systemd Service

Create `/etc/systemd/system/tui-seanyang-ca.service`:

```ini
[Unit]
Description=tui.seanyang.ca SSH TUI server
After=network.target

[Service]
Type=simple
ExecStart=/usr/local/bin/tui-seanyang-ca
Environment=SSH_PORT=22
Environment=SSH_HOST_KEY=/var/lib/tui-seanyang-ca/host_key
Environment=RUST_LOG=info
Restart=on-failure
RestartSec=5

NoNewPrivileges=true
ProtectSystem=strict
ReadWritePaths=/var/lib/tui-seanyang-ca

[Install]
WantedBy=multi-user.target
```

```bash
sudo mkdir -p /var/lib/tui-seanyang-ca
sudo cp tui-seanyang-ca /usr/local/bin/
sudo systemctl daemon-reload
sudo systemctl enable --now tui-seanyang-ca
```

---

## License

[MIT](LICENSE)
