Register-ArgumentCompleter -Native -CommandName __BIN__ -ScriptBlock {
    param($wordToComplete, $commandAst, $cursorPosition)
    $words = @()
    foreach ($element in $commandAst.CommandElements) {
        if ($element.Extent.StartOffset -ge $cursorPosition) { break }
        $words += $element.Extent.Text
    }
    if ($wordToComplete -eq '') { $words += '' }
    $previous = $env:JIRA_COMPLETE
    try {
        $env:JIRA_COMPLETE = 'powershell'
        & __BIN__ -- @words | ForEach-Object {
            $parts = $_ -split "`t", 2
            $help = if ($parts.Length -eq 2) { $parts[1] } else { $parts[0] }
            [System.Management.Automation.CompletionResult]::new($parts[0], $parts[0], 'ParameterValue', $help)
        }
    } finally {
        $env:JIRA_COMPLETE = $previous
    }
}
