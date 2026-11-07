$ErrorActionPreference = 'Stop'
$log = 'E:\Projects\debloat\scripts\install-hosts.log'
try {
  $hostsPath = "$env:windir\System32\drivers\etc\hosts"
  $src = 'E:\Projects\debloat\scripts\hosts.new'
  attrib -r $hostsPath 2>$null
  Copy-Item $src $hostsPath -Force
  ipconfig /flushdns | Out-Null
  $sz = (Get-Item $hostsPath).Length
  "OK wrote $sz bytes to $hostsPath" | Out-File $log -Encoding ASCII
} catch {
  "ERROR: $($_.Exception.Message)" | Out-File $log -Encoding ASCII
}
