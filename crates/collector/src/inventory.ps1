# Prints what a Windows computer is, in the form that inventory.sh describes.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false

function Run($name, [scriptblock]$block) {
  "@@ $name"
  try {
    & $block | ForEach-Object { " $_" }
    ' 0'
  } catch {
    ' 1'
    '!' + ($_.Exception.Message -replace '\s+', ' ')
  }
}

'@@ on Windows'
Run 'system' {
  $release = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
  (Get-CimInstance Win32_OperatingSystem).Caption + ' ' + $release.DisplayVersion
}
Run 'kernel' {
  $release = Get-ItemProperty 'HKLM:\SOFTWARE\Microsoft\Windows NT\CurrentVersion'
  (Get-CimInstance Win32_OperatingSystem).Version + '.' + $release.UBR
}
Run 'computer' {
  $computer = Get-CimInstance Win32_ComputerSystem
  $board = Get-CimInstance Win32_BaseBoard
  'sys_vendor=' + $computer.Manufacturer
  'product_name=' + $computer.Model
  'product_version=' + (Get-CimInstance Win32_ComputerSystemProduct).Version
  'board_vendor=' + $board.Manufacturer
  'board_name=' + $board.Product
}
Run 'cpu' {
  Get-CimInstance Win32_Processor | ForEach-Object { $_.Name }
  [Environment]::ProcessorCount
}
Run 'memory' {
  (Get-CimInstance Win32_PhysicalMemory | Measure-Object Capacity -Sum).Sum
  (Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory
}
Run 'disks' {
  Get-Disk | ForEach-Object { '{0}|{1}|{2}' -f $_.BusType, $_.Size, $_.FriendlyName }
}
Run 'gpus' {
  Get-CimInstance Win32_VideoController | ForEach-Object { $_.Name }
}
Run 'addresses' {
  Get-NetIPAddress -AddressState Preferred |
    ForEach-Object { '{0}|{1}|{2}' -f $_.InterfaceAlias, $_.SuffixOrigin, $_.IPAddress }
}
Run 'route' {
  Get-NetRoute | Where-Object { $_.DestinationPrefix -in '0.0.0.0/0', '::/0' } |
    Sort-Object { $_.RouteMetric + $_.InterfaceMetric } | ForEach-Object { $_.InterfaceAlias }
}
'@@ end'
