# -RootOwnerOnly: the installer asks this before it copies anything (and again
# right before the first package write). It runs only the install-root checks
# below (canonical local path, no reparse point on the root or any ancestor,
# owner) and stops before the ui-dist tree. A root that is definitely absent
# (the system answers "not found") is a fresh install: the nearest existing
# ancestor is checked instead (no reparse point on the way up, a directory, an
# owner that is this user or a system principal). Any other lookup failure
# (access denied, I/O error) is NOT "absent": the check fails closed. The owner
# rule is the same code as the prune, so the early check can never be weaker
# than the later refusal.
param([switch]$RootOwnerOnly)
$ErrorActionPreference = 'Stop'

# The installer may inherit PSModulePath from a PowerShell launcher. Resolve
# built-in security commands from this Windows PowerShell installation first.
$builtInModules = [IO.Path]::Combine($PSHOME, 'Modules')
$env:PSModulePath = $builtInModules + [IO.Path]::PathSeparator + $env:PSModulePath
Import-Module -Name ([IO.Path]::Combine($builtInModules, 'Microsoft.PowerShell.Security', 'Microsoft.PowerShell.Security.psd1')) -ErrorAction Stop

$raw = $env:SHELLX_CUT_INSTALL_ROOT
if ($raw -notmatch '^[A-Za-z]:\\') { throw 'Install root must be a local absolute path' }
$root = [IO.Path]::GetFullPath($raw).TrimEnd('\')
if ($root -match '^[A-Za-z]:$' -or
    -not [string]::Equals($raw.TrimEnd('\'), $root, [StringComparison]::OrdinalIgnoreCase)) {
  throw 'Install root must be canonical and below a local drive'
}
$target = [IO.Path]::Combine($root, 'ui-dist')
if (-not [string]::Equals([IO.Path]::GetDirectoryName($target), $root, [StringComparison]::OrdinalIgnoreCase)) {
  throw 'UI path escaped install root'
}

$owner = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
$administrators = 'S-1-5-32-544'
$localAppData = [IO.Path]::GetFullPath([Environment]::GetFolderPath('LocalApplicationData')).TrimEnd('\')
function Is-UnderLocalAppData([string]$path) {
  return [string]::Equals($path, $localAppData, [StringComparison]::OrdinalIgnoreCase) -or
    $path.StartsWith($localAppData + '\', [StringComparison]::OrdinalIgnoreCase)
}
function Assert-RealOwned([string]$path) {
  $item = Get-Item -LiteralPath $path -Force -ErrorAction Stop
  if (($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Reparse path: $path" }
  $acl = Get-Acl -LiteralPath $path -ErrorAction Stop
  $actualOwner = $acl.GetOwner([Security.Principal.SecurityIdentifier]).Value
  if ($actualOwner -eq $owner) { return $item }
  if ($actualOwner -ne $administrators -or -not (Is-UnderLocalAppData $root)) {
    throw "CUT_FOREIGN_OWNER: Foreign owner: $path"
  }
  $hasFullControl = @($acl.Access | Where-Object {
    if ($_.AccessControlType -ne [Security.AccessControl.AccessControlType]::Allow) { return $false }
    try { $identitySid = $_.IdentityReference.Translate([Security.Principal.SecurityIdentifier]).Value } catch { return $false }
    $identitySid -eq $owner -and (($_.FileSystemRights -band [Security.AccessControl.FileSystemRights]::FullControl) -eq [Security.AccessControl.FileSystemRights]::FullControl)
  }).Count -gt 0
  if (-not $hasFullControl) { throw "CUT_FOREIGN_OWNER: Foreign owner: $path" }
  return $item
}

# $null only when the system says the node does not exist. Test-Path also says
# false for an access-denied node, which must never pass as "absent".
function Get-NodeAttributes([string]$path) {
  try { return [IO.File]::GetAttributes($path) }
  catch [IO.FileNotFoundException] { return $null }
  catch [IO.DirectoryNotFoundException] { return $null }
}
$cursor = $root
$nearest = $null
while ($cursor) {
  $attributes = Get-NodeAttributes $cursor
  if ($null -ne $attributes) {
    if (($attributes -band [IO.FileAttributes]::ReparsePoint) -ne 0) { throw "Reparse ancestor: $cursor" }
    if ($null -eq $nearest) { $nearest = $cursor }
  }
  $parent = [IO.Path]::GetDirectoryName($cursor)
  if (-not $parent -or $parent -eq $cursor) { break }
  $cursor = $parent
}
if ($null -eq $nearest) { throw "No part of the install root can be read: $root" }
if (-not [string]::Equals($nearest, $root, [StringComparison]::OrdinalIgnoreCase)) {
  if (-not $RootOwnerOnly) { throw "Install root does not exist: $root" }
  # A fresh folder will be created inside $nearest: it must be a real directory
  # that no other ordinary account owns.
  $existing = Get-Item -LiteralPath $nearest -Force -ErrorAction Stop
  if (-not $existing.PSIsContainer) { throw "Install root has a file as ancestor: $nearest" }
  $existingOwner = (Get-Acl -LiteralPath $nearest -ErrorAction Stop).GetOwner([Security.Principal.SecurityIdentifier]).Value
  $systemOwners = @($owner, $administrators, 'S-1-5-18', 'S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464')
  if ($systemOwners -notcontains $existingOwner) { throw "CUT_FOREIGN_OWNER: Foreign owner: $nearest" }
  exit 0
}
if (-not (Assert-RealOwned $root).PSIsContainer) { throw 'Install root is not a directory' }
if ($RootOwnerOnly) { exit 0 }
if (-not (Assert-RealOwned $target).PSIsContainer) { throw 'UI root is not a directory' }

$files = New-Object 'System.Collections.Generic.List[object]'
$directories = New-Object 'System.Collections.Generic.List[object]'
function Visit-Tree([string]$path, [string]$relative) {
  $item = Assert-RealOwned $path
  if ($item.PSIsContainer) {
    $directories.Add([pscustomobject]@{ path = $path; relative = $relative })
    foreach ($child in Get-ChildItem -LiteralPath $path -Force -ErrorAction Stop) {
      $childRelative = if ($relative) { "$relative/$($child.Name)" } else { $child.Name }
      Visit-Tree $child.FullName $childRelative
    }
  } else {
    $files.Add([pscustomobject]@{ path = $path; relative = $relative })
  }
}
Visit-Tree $target ''

$identityPath = [IO.Path]::Combine($target, '.shellx-cut-ui-identity.json')
if (-not ($files | Where-Object { $_.path -eq $identityPath })) { throw 'Packaged UI manifest is missing' }
$identity = Get-Content -LiteralPath $identityPath -Raw -ErrorAction Stop | ConvertFrom-Json -ErrorAction Stop
if ($identity.schema -ne 'shellx-cut/ui-dist-identity@1' -or
    $null -eq $identity.dist -or $null -eq $identity.dist.files) { throw 'Packaged UI manifest is invalid' }
$expected = New-Object 'System.Collections.Generic.Dictionary[string,string]' ([StringComparer]::OrdinalIgnoreCase)
foreach ($entry in $identity.dist.files) {
  $name = [string]$entry.path
  $sha = [string]$entry.sha256
  if ($name -notmatch '^[A-Za-z0-9._/-]+$' -or
      @($name.Split('/') | Where-Object { $_ -eq '' -or $_ -eq '.' -or $_ -eq '..' }).Count -ne 0 -or
      $name -eq '.shellx-cut-ui-identity.json' -or
      $sha -cnotmatch '^[a-f0-9]{64}$' -or $expected.ContainsKey($name)) {
    throw "Packaged UI manifest contains an unsafe or duplicate path: $name"
  }
  $expected.Add($name, $sha)
}
if (-not $expected.ContainsKey('index.html')) { throw 'Packaged UI manifest has no index.html' }
foreach ($entry in $expected.GetEnumerator()) {
  $file = @($files | Where-Object { [string]::Equals($_.relative, $entry.Key, [StringComparison]::OrdinalIgnoreCase) })
  if ($file.Count -ne 1) { throw "Packaged UI file missing: $($entry.Key)" }
  $actual = (Get-FileHash -LiteralPath $file[0].path -Algorithm SHA256 -ErrorAction Stop).Hash.ToLowerInvariant()
  if ($actual -ne $entry.Value) { throw "Packaged UI file hash mismatch: $($entry.Key)" }
}

# The preflight above checks the whole tree before any old file is removed.
foreach ($file in $files) {
  if ($file.relative -eq '.shellx-cut-ui-identity.json' -or $expected.ContainsKey($file.relative)) { continue }
  $null = Assert-RealOwned $file.path
  Remove-Item -LiteralPath $file.path -Force -ErrorAction Stop
}
foreach ($directory in @($directories | Where-Object { $_.relative } | Sort-Object { $_.relative.Split('/').Count } -Descending)) {
  $null = Assert-RealOwned $directory.path
  if (@(Get-ChildItem -LiteralPath $directory.path -Force -ErrorAction Stop).Count -eq 0) {
    Remove-Item -LiteralPath $directory.path -Force -ErrorAction Stop
  }
}
