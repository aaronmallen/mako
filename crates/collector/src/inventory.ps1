# Prints what a Windows computer is, in the form that inventory.sh describes.
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
[Console]::OutputEncoding = New-Object Text.UTF8Encoding $false

function Run($name, [scriptblock]$block) {
  "@@ $name"
  try {
    # The name of a program can hold line breaks, and its next line could pass for the start of a part.
    & $block | ForEach-Object { ' ' + ("$_" -replace '[\r\n]', ' ') }
    ' 0'
  } catch {
    ' 1'
    '!' + ($_.Exception.Message -replace '\s+', ' ')
  }
}

# Runs a program and ends it after ten seconds.
function Ask($program, $arguments) {
  $start = New-Object Diagnostics.ProcessStartInfo $program, $arguments
  $start.CreateNoWindow = $true
  $start.RedirectStandardError = $true
  $start.RedirectStandardOutput = $true
  $start.StandardOutputEncoding = [Text.Encoding]::UTF8
  $start.UseShellExecute = $false
  $process = [Diagnostics.Process]::Start($start)
  $output = $process.StandardOutput.ReadToEndAsync()
  $complaint = $process.StandardError.ReadToEndAsync()
  if (-not $process.WaitForExit(10000)) {
    $process.Kill()
    throw 'it did not answer in time'
  }
  if ($process.ExitCode -ne 0) { throw $complaint.Result }
  $output.Result -split "`r?`n" | Where-Object { $_ }
}

# Names each field that it reads, since the others often hold secrets.
function Containers($program, $image) {
  $ids = @(Ask $program 'ps -aq --no-trunc')
  if ($ids.Count -eq 0) { return }
  $fields = '{{.Name}}|{{' + $image + '}}|{{.Image}}|{{.State.Running}}|{{json .NetworkSettings.Ports}}'
  Ask $program ('container inspect --format "' + $fields + '" ' + ($ids -join ' '))
}

function Find-Program($name) {
  (Get-Command $name -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1).Source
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
Run 'ports' {
  $names = @{}
  Get-Process | ForEach-Object { $names[[int]$_.Id] = $_.ProcessName }
  Get-NetTCPConnection -State Listen |
    ForEach-Object { 'tcp|{0}|{1}|{2}' -f $_.LocalAddress, $_.LocalPort, $names[[int]$_.OwningProcess] }
  Get-NetUDPEndpoint |
    ForEach-Object { 'udp|{0}|{1}|{2}' -f $_.LocalAddress, $_.LocalPort, $names[[int]$_.OwningProcess] }
  $range = Get-NetUDPSetting | Select-Object -First 1
  $first = [int]$range.DynamicPortRangeStartPort
  'range {0} {1}' -f $first, ($first + $range.DynamicPortRangeNumberOfPorts - 1)
}
# The lists of the computer, of its 32-bit programs and of this user.
Run 'programs' {
  $lists = 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
    'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
  foreach ($list in $lists) {
    if (-not (Test-Path $list)) { continue }
    Get-ItemProperty $list | Where-Object {
      # Windows hides the rest from its own list too.
      $_.DisplayName -and $_.SystemComponent -ne 1 -and -not $_.ParentKeyName -and -not $_.ReleaseType
    } | ForEach-Object { ('{0}' -f $_.DisplayName).Trim() + "`t" + $_.DisplayVersion }
  }
}
# Another computer has docs of its own, so an engine that runs there gives nothing here. `DOCKER_HOST` and
# `DOCKER_CONTEXT` count in this answer.
$docker = Find-Program 'docker.exe'
if ($docker) {
  Run 'docker' {
    $engine = Ask $docker 'context inspect --format "{{.Endpoints.docker.Host}}"'
    if (-not $engine) { throw 'docker does not say where it runs' }
    if ($engine -match '^(unix:|npipe:/+\./)') { Containers $docker '.Config.Image' }
  }
}
# Podman always calls its engine remote, since that runs in a virtual machine of its own.
$podman = Find-Program 'podman.exe'
if ($podman) {
  Run 'podman' {
    $local = '^(unix:|npipe:/+\./)'
    if ($env:CONTAINER_HOST -and $env:CONTAINER_HOST -notmatch $local) { return }
    if (-not $env:CONTAINER_HOST -or $env:CONTAINER_CONNECTION) {
      $fields = '{{.Name}}|{{.IsMachine}}|{{.URI}}|{{.Default}}'
      $connection = Ask $podman ('system connection list --format "' + $fields + '"') | Where-Object {
        $name, $null, $null, $default = $_ -split '\|'
        if ($env:CONTAINER_CONNECTION) { $name -ceq $env:CONTAINER_CONNECTION } else { $default -eq 'true' }
      } | Select-Object -First 1
      if (-not $connection) { throw 'podman does not say where it runs' }
      $null, $machine, $address, $null = $connection -split '\|'
      if ($machine -ne 'true' -and $address -notmatch $local) { return }
    }
    Containers $podman '.ImageName'
  }
}
'@@ end'
