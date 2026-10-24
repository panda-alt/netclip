# netclip 一键安装：把 netclip.exe 注册成登录自启的计划任务。
#
# 用法：右键本文件 ->「使用 PowerShell 运行」，按提示授权即可。
# 装完后每次登录自动启动 netclip.exe --hidden（无窗口、最高权限）。
# 卸载：运行同目录的 uninstall.ps1。

$ErrorActionPreference = 'Stop'
$TaskName = 'netclip'

function Wait-Enter($text) {
    Read-Host $text | Out-Null
}

try {
    $here = Split-Path -Parent $MyInvocation.MyCommand.Path

    # netclip.exe 在哪：优先脚本同目录（部署布局），其次源码树的 dist\netclip\。
    $exe = Join-Path $here 'netclip.exe'
    if (-not (Test-Path $exe)) {
        $exe = Join-Path $here 'dist\netclip\netclip.exe'
    }
    if (-not (Test-Path $exe)) {
        Write-Host "[错误] 没找到 netclip.exe（找过：$here 和 $here\dist\netclip）" -ForegroundColor Red
        Write-Host '       请把本脚本和 netclip.exe 放在同一个文件夹里再运行。'
        Wait-Enter '按回车退出'
        exit 1
    }
    $dir = Split-Path -Parent $exe

    if (-not (Test-Path (Join-Path $dir 'config.toml'))) {
        Write-Host "[提示] $dir 里还没有 config.toml，装完后先配置一次：" -ForegroundColor Yellow
        Write-Host "       cd /d `"$dir`"  然后  netclip.exe --gen-config  并编辑它"
    }

    # 注册"最高权限"任务需要管理员；当前不是就自己提权重跑一次。
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass',
            '-File', ('"{0}"' -f $MyInvocation.MyCommand.Path)
        )
        exit
    }

    $action   = New-ScheduledTaskAction -Execute $exe -Argument '--hidden' -WorkingDirectory $dir
    $trigger  = New-ScheduledTaskTrigger -AtLogOn -User $env:USERNAME
    # ExecutionTimeLimit 置零 = 取消时间上限：计划任务默认"运行超过 3 天就停止"，
    # 而 netclip 要一直常驻，不取消的话三天后会被系统悄悄杀掉。
    $settings = New-ScheduledTaskSettingsSet -AllowStartIfOnBatteries -DontStopIfGoingOnBatteries `
        -StartWhenAvailable -ExecutionTimeLimit (New-TimeSpan -Seconds 0)

    Register-ScheduledTask -TaskName $TaskName -Action $action -Trigger $trigger `
        -Settings $settings -RunLevel Highest -Force | Out-Null

    Start-ScheduledTask -TaskName $TaskName
    Write-Host "[OK] 已安装并启动（任务名 $TaskName，登录自启 netclip.exe --hidden）" -ForegroundColor Green
    Write-Host '     卸载请运行同目录的 uninstall.ps1'
    Wait-Enter '按回车退出'
}
catch {
    Write-Host "[错误] $_" -ForegroundColor Red
    Wait-Enter '按回车退出'
    exit 1
}
