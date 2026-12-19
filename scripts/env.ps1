#requires -Version 7.4
# SPDX-License-Identifier: GPL-2.0-only
$ErrorActionPreference = 'Stop'
$root = Split-Path $PSScriptRoot -Parent
$workspace = $root
$tools = Join-Path $root '.tools'
if (!$env:CARGO_HOME) {
    $env:CARGO_HOME = Join-Path $HOME '.cargo'
}
function Assert-NekoExit {
    if ($LASTEXITCODE -ne 0) { throw "命令失败 $LASTEXITCODE" }
}
