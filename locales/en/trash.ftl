# Trash, delete for good, rename and new folder
trash-done =
    { $count ->
        [one] { $count } file moved to the trash
       *[other] { $count } files moved to the trash
    }
trash-done-one = { $name } moved to the trash
trash-undo = Undo
trash-undone =
    { $count ->
        [one] { $count } file is back
       *[other] { $count } files are back
    }
trash-ask =
    { $count ->
        [one] Move { $count } file to the trash?
       *[other] Move { $count } files to the trash?
    }
trash-delete-ask =
    { $count ->
        [one] Delete { $count } file for good?
       *[other] Delete { $count } files for good?
    }
trash-delete-text = This can't be undone.
trash-none = This drive has no trash.
trash-delete = Delete
trash-move = Move to the trash
trash-cancel = Cancel
trash-deleted =
    { $count ->
        [one] { $count } file deleted
       *[other] { $count } files deleted
    }
trash-failed =
    { $count ->
        [one] { $count } file could not be deleted
       *[other] { $count } files could not be deleted
    }
trash-nothing = There is nothing to undo
trash-nothing-again = There is nothing to redo
trash-undo-failed =
    { $count ->
        [one] { $count } change could not be undone
       *[other] { $count } changes could not be undone
    }
trash-undo-done = Undone
files-in-use = Another program is using it
files-denied = You have no permission for it
files-taken = Something else has its name now
files-gone = It is not there any more
files-no-space = There is no room left on the drive
files-not-here = Files on a server or in an archive can't be changed here
rename-title = New name
rename-keep = Rename
rename-exists = { $name } is already in this folder
rename-wrong = A file can't have this name
rename-failed = The name was not changed
rename-done = Renamed to { $name }
new-folder-name = New folder
new-folder-failed = The folder was not made
