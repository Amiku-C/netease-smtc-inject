$ErrorActionPreference = "Continue"
$log = "$env:LOCALAPPDATA\ncm-inject-script.log"
"script start $(Get-Date)" | Out-File $log -Encoding utf8

# 1. kill cloudmusic (now elevated)
& taskkill /F /T /IM cloudmusic.exe 2>&1 | Out-File $log -Append -Encoding utf8
Start-Sleep -Seconds 3
$left = Get-Process cloudmusic -ErrorAction SilentlyContinue
if ($left) {
    foreach ($p in $left) { & taskkill /F /T /PID $p.Id 2>&1 | Out-File $log -Append -Encoding utf8 }
    Start-Sleep -Seconds 3
}
"remaining after kill: $((Get-Process cloudmusic -ErrorAction SilentlyContinue).Count)" | Out-File $log -Append -Encoding utf8

# 2. relaunch cloudmusic
Start-Process "D:\CloudMusic\cloudmusic.exe"
"cloudmusic launched" | Out-File $log -Append -Encoding utf8

# 3. wait for startup
Start-Sleep -Seconds 25
"cloudmusic procs: $((Get-Process cloudmusic -ErrorAction SilentlyContinue).Count)" | Out-File $log -Append -Encoding utf8

# 4. inject payload
$injector = "C:\Users\19771\WorkBuddy\2026-11-30-13-06-29\netease-smtc-inject\target\x86_64-pc-windows-gnu\release\injector.exe"
$out = & $injector 2>&1
$out | Out-File $log -Append -Encoding utf8
"script done $(Get-Date)" | Out-File $log -Append -Encoding utf8
