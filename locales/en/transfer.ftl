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
share-title =
    { $count ->
        [one] Share { $name }
       *[other] Share { $count } files
    }
share-text = Anyone with the link can open it, without an account.
share-password = Password, if you want one
share-for = Works for
share-hour = An hour
share-day = A day
share-week = A week
share-month = 30 days
share-always = Until you end it
share-write = Others may add files
share-make = Make the link
share-close = Close
share-copied = The link is on the clipboard
share-copy = Copy the link
share-yours = Your links
share-end = End
share-left-minutes = { $count } min left
share-left-hours = { $count } h left
share-left-days = { $count } days left
share-over = Ended
share-has-password = With a password
share-cannot = This server can't make links

# Folders of servers that stay on this computer.
offline-done = { $count ->
    [one] { $name } is offline: 1 file
   *[other] { $name } is offline: { $count } files
}
offline-stopped = { $name } is only partly offline. Keep it offline again to go on.
offline-failed = { $count ->
    [one] 1 file of { $name } could not be fetched
   *[other] { $count } files of { $name } could not be fetched
}
offline-dropped = { $name } is no longer kept offline
offline-only-servers = Only for a folder on a server that may keep files here
offline-not-kept = This folder is not kept offline

# Files of servers and archives for other programs.
handed-ready = { $count ->
    [one] 1 file is ready to paste in other programs
   *[other] { $count } files are ready to paste in other programs
}
handed-too-large = Only FastMedia can paste these. More than { $size } is not fetched for other programs, so use Save a copy.
handed-failed = { $count ->
    [one] The file could not be fetched for another program
   *[other] The files could not be fetched for other programs
}

# A message of the system while another window is in front.
transfer-ended = The files are there
transfer-ended-files = { $count ->
    [one] 1 file
   *[other] { $count } files
}

# How much is in a folder.
size-counting = Counting what is in { $name }
size-of-folder = { $name }: { $size }, { $files ->
    [one] 1 file
   *[other] { $files } files
} in { $folders ->
    [one] 1 folder
   *[other] { $folders } folders
}
size-closed = { $count ->
    [one] 1 folder could not be read.
   *[other] { $count } folders could not be read.
}
size-failed = { $name } could not be counted.
size-no-folder = Choose one folder
