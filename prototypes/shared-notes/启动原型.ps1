#requires -Version 7.0

$appPath = Join-Path $PSScriptRoot 'app.py'
$checkRuntime = 'import sys, tkinter; sys.exit(sys.version_info < (3, 10))'

foreach ($name in 'python.exe', 'py.exe') {
    $interpreters = Get-Command -Name $name -CommandType Application -All -ErrorAction SilentlyContinue
    $options = if ($name -eq 'py.exe') { @('-3') } else { @() }
    foreach ($python in $interpreters) {
        & $python.Source @options -B -c $checkRuntime 2>$null
        if ($LASTEXITCODE -eq 0) {
            & $python.Source @options -B $appPath @args
            exit $LASTEXITCODE
        }
    }
}

[Console]::Error.WriteLine('需要带 Tk 的 Python 3.10 或更新版本。请在 pwsh 中激活 Python 环境，再运行此脚本。')
exit 1
