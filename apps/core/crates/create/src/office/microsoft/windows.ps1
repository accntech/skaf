# Invoked by Skaf with Windows PowerShell 5.1 in an STA process.
# Environment variables carry paths without evaluating them as PowerShell.
$ErrorActionPreference = 'Stop'
Set-StrictMode -Version 2.0
$appName = $env:SKAF_OFFICE_APP
$inputPath = $env:SKAF_OFFICE_INPUT
$outputPath = $env:SKAF_OFFICE_OUTPUT
$recoveryPath = $env:SKAF_OFFICE_RECOVERY
$office = $null
$access = @{ Kind = 'Unavailable' }
$mutex = $null
$locked = $false
$originalSettings = $null
$failure = $null
$cleanupOk = $true

try {
    if ($appName -notin @('Word', 'Excel', 'PowerPoint')) {
        throw 'Unknown Microsoft Office application'
    }
    $comType = [Type]::GetTypeFromProgID("$appName.Application", $false)
    if ($null -eq $comType) {
        # Reserved for absence, never a generic conversion failure.
        exit 42
    }

    # PowerPoint can share a running instance; serialize app-wide settings.
    $sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value
    $mutex = New-Object Threading.Mutex($false, "Local\skaf-office-$sid")
    try {
        $locked = $mutex.WaitOne([int]$env:SKAF_OFFICE_TIMEOUT_MS)
    } catch [Threading.AbandonedMutexException] {
        $locked = $true
    }
    if (-not $locked) { throw 'Another Skaf Office conversion is running' }

    # Word and Excel create separate automation instances. PowerPoint may reuse
    # an existing process, which must never be quit by this worker.
    $powerPointWasRunning = @(Get-Process -Name POWERPNT -ErrorAction SilentlyContinue).Count -gt 0
    $ownership = if ($appName -eq 'PowerPoint' -and $powerPointWasRunning) { 'Shared' } else { 'Owned' }
    $office = @{ Ownership = $ownership; Application = [Activator]::CreateInstance($comType) }
    $application = $office.Application
    switch ($appName) {
        'Word' { $documents = $application.Documents }
        'Excel' { $documents = $application.Workbooks }
        'PowerPoint' { $documents = $application.Presentations }
    }
    if ($null -ne $documents) {
        $access = @{ Kind = 'Collection'; Collection = $documents }
    }
    $originalSettings = [ordered]@{
        Application = $appName
        StagedInput = $inputPath
        AutomationSecurity = $application.AutomationSecurity
        DisplayAlerts = $application.DisplayAlerts
    }
    if ($appName -eq 'Excel') { $originalSettings.EnableEvents = $application.EnableEvents }
    # Retain original settings if an unresponsive COM call prevents finally.
    $originalSettings | ConvertTo-Json | Set-Content -LiteralPath $recoveryPath -Encoding UTF8
    $application.AutomationSecurity = 3 # msoAutomationSecurityForceDisable
    switch ($appName) {
        'Word' { $application.DisplayAlerts = 0 }
        'Excel' {
            $application.DisplayAlerts = $false
            $application.EnableEvents = $false
        }
        'PowerPoint' { $application.DisplayAlerts = 1 } # ppAlertsNone
    }

    $missing = [Type]::Missing
    switch ($appName) {
        'Word' {
            # Read-only, no recent-file entry, no conversion dialog, hidden.
            $document = $documents.Open($inputPath, $false, $true, $false,
                '', '', $false, '', '', $missing, $missing, $false)
        }
        'Excel' {
            # Disable link updates, open read-only, ignore read-only advice,
            # suppress password prompting and omit the recent-file entry.
            $document = $documents.Open($inputPath, 0, $true, $missing,
                '', '', $true, $missing, $missing, $true, $false, $missing, $false)
        }
        'PowerPoint' { $document = $documents.Open($inputPath, -1, 0, 0) } # read-only, no window
    }
    if ($null -ne $document) { $access = @{ Kind = 'Open'; Collection = $documents; Document = $document } }
    switch ($appName) {
        'Word' { $document.ExportAsFixedFormat($outputPath, 17, $false) } # wdExportFormatPDF
        'Excel' {
            # Export the workbook, honoring saved print areas and pagination.
            $document.ExportAsFixedFormat(0, $outputPath, 0, $false, $false,
                $missing, $missing, $false) # xlTypePDF, standard quality
        }
        'PowerPoint' { $document.SaveAs($outputPath, 32) } # ppSaveAsPDF
    }
} catch {
    $failure = $_.Exception.Message
} finally {
    # Open can throw after creating the document. Recover only our exact staged
    # path, never an arbitrary active document or a user's existing document.
    if ($access.Kind -eq 'Collection') {
        try {
            for ($index = $access.Collection.Count; $index -ge 1; $index--) {
                $candidate = $access.Collection.Item($index)
                if ($candidate.FullName -eq $inputPath -or $candidate.FullName -eq $outputPath) {
                    $access = @{ Kind = 'Open'; Collection = $access.Collection; Document = $candidate }
                    break
                }
                [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($candidate)
            }
        } catch {
            $cleanupOk = $false
            [Console]::Error.WriteLine("Could not locate staged document for cleanup: $($_.Exception.Message)")
        }
    }
    if ($access.Kind -eq 'Open') {
        try {
            if ($appName -eq 'PowerPoint') {
                $access.Document.Saved = -1
                $access.Document.Close()
            } elseif ($appName -eq 'Word') {
                $access.Document.Close(0) # wdDoNotSaveChanges
            } else {
                $access.Document.Close($false)
            }
        } catch {
            $cleanupOk = $false
            [Console]::Error.WriteLine("Could not close staged document: $($_.Exception.Message)")
        }
    }
    if ($null -ne $originalSettings) {
        # Restore independently so one failed setter does not skip the others.
        foreach ($property in @('AutomationSecurity', 'DisplayAlerts', 'EnableEvents')) {
            if ($originalSettings.Contains($property)) {
                try { $office.Application.$property = $originalSettings[$property] }
                catch {
                    $cleanupOk = $false
                    [Console]::Error.WriteLine("Could not restore ${property}: $($_.Exception.Message)")
                }
            }
        }
    }
    if ($null -ne $office -and $office.Ownership -eq 'Owned' -and $access.Kind -ne 'Unavailable' -and $cleanupOk) {
        try {
            # Never close other documents, including anything opened meanwhile.
            if ($access.Collection.Count -eq 0) { $office.Application.Quit() }
        } catch {
            $cleanupOk = $false
            [Console]::Error.WriteLine("Could not close automation instance: $($_.Exception.Message)")
        }
    }
    $references = @(
        if ($access.Kind -eq 'Open') { ,$access.Document }
        if ($access.Kind -ne 'Unavailable') { ,$access.Collection }
        if ($null -ne $office) { ,$office.Application }
    )
    foreach ($reference in $references) {
        if ($null -ne $reference -and [Runtime.InteropServices.Marshal]::IsComObject($reference)) {
            try { [void][Runtime.InteropServices.Marshal]::FinalReleaseComObject($reference) }
            catch { $cleanupOk = $false }
        }
    }
    if ($cleanupOk -and (Test-Path -LiteralPath $recoveryPath)) {
        Remove-Item -LiteralPath $recoveryPath -Force
    }
    if ($locked) { $mutex.ReleaseMutex() }
    if ($null -ne $mutex) { $mutex.Dispose() }
}
if ($null -ne $failure) {
    [Console]::Error.WriteLine($failure)
    exit 1
}
if (-not $cleanupOk) { exit 1 }
exit 0
