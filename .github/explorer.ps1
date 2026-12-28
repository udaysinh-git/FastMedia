# Prints the files that are chosen in the windows of Explorer. A runner takes a while to open the
# first one.
$shell = New-Object -ComObject Shell.Application
foreach ($try in 1..30) {
    $windows = @($shell.Windows())
    $chosen = @($windows | ForEach-Object { $_.Document.SelectedItems() } | ForEach-Object { $_.Path })
    if ($chosen) { break }
    Start-Sleep 1
}
"After $try tries: $(@(Get-Process explorer -ErrorAction Ignore).Count) explorer, $($windows.Count) windows"
$windows | ForEach-Object { "Window: $($_.LocationURL)" }
$chosen | ForEach-Object { "Chosen: $_" }
$windows | ForEach-Object { "In focus: $($_.Document.FocusedItem.Path)" }
