param(
    [Parameter(Mandatory)]
    [ValidatePattern('^v[0-9]+\.[0-9]+\.[0-9]+$')]
    [string] $Tag,

    [Parameter(Mandatory)]
    [string] $RepositoryUrl
)

# Download links shown at the top of the release notes, DFlow first. GitHub lists
# release assets by file name, which puts dflow-notes.exe before dflow.exe.
$download = "$($RepositoryUrl.TrimEnd('/'))/releases/download/$Tag"
$tray = "$download/dflow.exe"
$notes = "$download/dflow-notes.exe"
@(
    "**Download:** [DFlow (``dflow.exe``)]($tray) · [DFlow Notes (``dflow-notes.exe``)]($notes)"
    "**下载：**[DFlow（``dflow.exe``）]($tray) · [DFlow 记事本（``dflow-notes.exe``）]($notes)"
) -join "`n`n"
