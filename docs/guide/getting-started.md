# Install and get started

## Install

The commands below run the installer from the repository's `master` branch. It selects
the latest release for your machine, verifies the download against its SHA-256 file,
then starts the native package installer. The package includes the desktop app,
daemon and CLI. You may be prompted for administrator access.

On supported Linux systems and macOS, run this in a terminal.

```sh
script=$(curl -fsSL https://raw.githubusercontent.com/AraneaDev/daedalus/master/packaging/install.sh) && bash -c "$script" --
```

On Windows x64, run this in PowerShell 7.

```powershell
& ([scriptblock]::Create((Invoke-RestMethod https://raw.githubusercontent.com/AraneaDev/daedalus/master/packaging/install.ps1)))
```

### Portable desktop client

If you already have a daemon, append `--portable` to the shell command or
`-Portable` to the PowerShell command. This installs only the desktop client,
without administrator access. Launch the executable directly from
`~/.local/share/daedalus/portable/daedalus-ui` on Linux and macOS or
`%LOCALAPPDATA%\Daedalus\portable\daedalus-ui.exe` on Windows. The installer
creates a `managed-v1` file beside it so you can opt into [client updates](updates.md).

### Manual installation

Download the installer for your machine from
[GitHub Releases](https://github.com/AraneaDev/daedalus/releases/latest).

| Platform | Asset | Installation |
| --- | --- | --- |
| Ubuntu 24.04 or compatible Debian-based Linux, x86-64 | `.deb` | Run `sudo apt install ./daedalus-<version>-amd64.deb`. Launch **Daedalus** from the applications menu. |
| Ubuntu 24.04 or compatible Debian-based Linux, ARM64 | `.deb` | Run `sudo apt install ./daedalus-<version>-arm64.deb`. Launch **Daedalus** from the applications menu. |
| Arch Linux, x86-64 | `.pkg.tar.zst` | Run `sudo pacman -U ./daedalus-<version>-1-x86_64.pkg.tar.zst`. Launch **Daedalus** from the applications menu. |
| macOS, Apple Silicon or Intel | `*-arm64.pkg` or `*-x86_64.pkg` | Open the package, follow Installer, then open **Daedalus** from Applications. CLI tools are linked in `/usr/local/bin`. |
| Windows, x64 | `.msi` | Open the setup wizard, choose **Install**, then launch **Daedalus** from Start. Open a new terminal to use the CLI. |

Portable archives are also available for Linux x86-64, Apple Silicon and Windows x64.
On Ubuntu 24.04, use the Debian package.

Packages include the UI, daemon and control CLI. The macOS and Windows installers are unsigned. Each
asset has a sibling SHA-256 checksum. Compare the downloaded file with its checksum using
`sha256sum` on Linux, `shasum -a 256` on macOS, or `Get-FileHash` in PowerShell.

## Open your first workspace

Launch **Daedalus** to set up your first workspace. Choose a project folder on the daemon host and
select **Review setup**. Daedalus reads the repository configuration and suggests commands
for the coding agent, development server, and tests. Review the commands and choose **Open
workspace**. Only the agent starts by default. Use **Run tests** when you are ready.

![Browser New workspace dialog with project fields, Recent projects, and Review setup](../screenshots/browser-new-workspace.png)

The review shows which executables the daemon can find. **Install here** shows the installer
command and runs it in a setup terminal on that host. When it exits, the review checks again
without discarding your command edits. For supported tools you can also open the official
installation guide and select **Check again**. A locked npm project without installed dependencies
offers a separate `npm ci` action.

![Desktop Setup Review with command checks and controls for opening the workspace](../screenshots/desktop-setup-review.png)

You can skip setup and reopen it from **+ Workspace**. Scroll **Recent projects** below the folder
and name fields, or use the arrow keys after focusing a project. On desktop, selecting a project
with a saved setup reopens its workspace and starts only its agent. In the browser, **Open saved
setup** opens the environment review. To start directly from a terminal in a repository, run:

```sh
daedalus-ui --dir . --agent shell
```

The UI starts the local daemon and opens the agent terminal. Select a named tab to switch
terminals. Choose **Split terminals** to show the
[side panels](./workspaces.md#choose-what-runs-in-each-side-panel), or
**Focus terminal** to work in one pane. On desktop, `Ctrl+Shift+Z` (`Cmd+Shift+Z` on macOS)
switches layouts. Drag a divider to resize the split.
Use the shell preset to try the workbench immediately. To use Claude, Codex or agy, install the
corresponding CLI on the daemon host and choose its preset with **Add agent** in the Agent pane.
Choose **Custom command** to run a different executable on the daemon host. Enter one argument
per line.
**Advanced launch options** lets you set a shell override and environment variables for a new Agent.
These commands are for the current launch. Use Workspace Settings to save a reusable preset.
Agent presets saved for the workspace also appear in **Add agent**.

![Desktop Add agent picker with built-in, custom, and saved choices](../screenshots/desktop-add-agent.png)
On desktop, `Enter` in the picker adds an agent and `Shift+Enter` replaces the selected Agent
pane. On either client, **Terminal actions** offers **Replace agent** for the selected Agent.

![Browser Terminal actions for the selected Agent terminal](../screenshots/browser-terminal-actions.png)
Choose **Add terminal** from the workspace launch menu to open a one-off Agent, Service, or
Runner. Select **Default shell**, a built-in or saved preset, or **Custom command**. Shell and
environment overrides under **Advanced launch options** apply only to that launch.
Docker and Compose are needed only for container workflows.

![Browser Add terminal form with the Runner role and a custom command selected](../screenshots/browser-add-terminal.png)

See [workspaces and terminals](workspaces.md) for saved launch presets and Git worktrees.
