# Files that appear while a folder is open
watch-new =
    { $count ->
        [one] { $count } new item
       *[other] { $count } new items
    }
watch-nothing = No new items
