# netclip 一键卸载：停止正在运行的 netclip，并移除开机自启的计划任务。
#
# 用法：右键本文件 ->「使用 PowerShell 运行」，按提示授权即可。
# 只动计划任务和进程，不删除程序文件和 config.toml。

$ErrorActionPreference = 'Stop'
$TaskName = 'netclip'

function Wait-Enter($text) {
    Read-Host $text | Out-Null
}

try {
    # 移除"最高权限"任务需要管理员；当前不是就自己提权重跑一次。
    $principal = New-Object Security.Principal.WindowsPrincipal([Security.Principal.WindowsIdentity]::GetCurrent())
    if (-not $principal.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)) {
        Start-Process powershell.exe -Verb RunAs -Wait -ArgumentList @(
            '-NoProfile', '-ExecutionPolicy', 'Bypass',
            '-File', ('"{0}"' -f $MyInvocation.MyCommand.Path)
        )
        exit
    }

    # netclip 常驻后台，先停掉。提权后的控制台杀提权进程没问题；
    # 没在跑就静默跳过。
    Stop-Process -Name 'netclip' -Force -ErrorAction SilentlyContinue

    try {
        Unregister-ScheduledTask -TaskName $TaskName -Confirm:$false -ErrorAction Stop
        Write-Host "[OK] 已卸载：计划任务 $TaskName 已移除，netclip 已停止" -ForegroundColor Green
    }
    catch {
        Write-Host "[提示] 没找到计划任务 $TaskName（可能已经卸载过了）" -ForegroundColor Yellow
    }
    Write-Host '     程序文件和 config.toml 保留在原处，不需要了可以手动删除。'
    Wait-Enter '按回车退出'
}
catch {
    Write-Host "[错误] $_" -ForegroundColor Red
    Wait-Enter '按回车退出'
    exit 1
}
