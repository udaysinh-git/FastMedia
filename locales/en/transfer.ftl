# Copy, paste, progress and conflicts
transfer-copied =
    { $count ->
        [one] { $count } file copied
       *[other] { $count } files copied
    }
transfer-moved =
    { $count ->
        [one] { $count } file moved
       *[other] { $count } files moved
    }
transfer-failed =
    { $count ->
        [one] { $count } file could not be transferred
       *[other] { $count } files could not be transferred
    }
transfer-cancelled = Stopped
transfer-progress = { $done } of { $total }, { $size } left
transfer-cancel = Cancel
transfer-pause = Pause
transfer-paused = Paused
transfer-waits = { $done } of { $total }, waiting for the server
transfer-unfinished =
    { $count ->
        [one] { $count } transfer is not finished
       *[other] { $count } transfers are not finished
    }
transfer-resume = Go on
transfer-discard = Forget
transfer-none-left = Every transfer is finished
transfer-open-first = Open this server first
transfer-no-downloads = Choose a folder for saved copies in the settings
transfer-none = No files are being copied or moved
transfer-nothing = There are no files on the clipboard
transfer-same-folder = The files are already in this folder
transfer-inside-itself = A folder can't go into itself
conflict-title = { $name } is already there
conflict-old = Already there
conflict-new = The new one
conflict-keep-both = Keep both
conflict-replace = Replace
conflict-skip = Skip
conflict-for-all = For all that follow
targets-copy = Copy to
targets-move = Move to
targets-recent = Recent
targets-other = Other folder
