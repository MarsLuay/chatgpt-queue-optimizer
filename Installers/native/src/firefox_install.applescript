-- No application activation, mouse coordinates, clipboard writes or global
-- keystrokes outside a selected Firefox debugger and its own file picker.
on exactButton(rootElement, namesList)
    tell application "System Events"
        set hits to {}
        repeat with e in entire contents of rootElement
            try
                if role of e is "AXButton" and name of e is in namesList then set end of hits to contents of e
            end try
        end repeat
        if (count of hits) is 1 then return item 1 of hits
    end tell
    return missing value
end exactButton

on hasText(rootElement, expected)
    tell application "System Events"
        repeat with e in entire contents of rootElement
            try
                if role of e is "AXStaticText" or role of e is "AXLink" then
                    if (name of e as text) contains expected then return true
                    if (value of e as text) contains expected then return true
                end if
            end try
        end repeat
    end tell
    return false
end hasText

on selectedDebugger(w)
    tell application "System Events"
        repeat with e in entire contents of w
            try
                if role of e is "AXWebArea" then
                    if ((value of attribute "AXURL" of e) as text) starts with "about:debugging" then return true
                end if
                if role of e is "AXTextField" then
                    if (value of e as text) is "about:debugging#/runtime/this-firefox" then return true
                end if
            end try
        end repeat
    end tell
    return false
end selectedDebugger

on run argv
    set bid to item 1 of argv
    set xpiPath to item 2 of argv
    set expectedId to item 3 of argv
    set xpiName to do shell script "/usr/bin/basename " & quoted form of xpiPath
    with timeout of 30 seconds
        tell application "System Events"
            set matches to application processes whose bundle identifier is bid
            if (count of matches) is 0 then return "background"
            if (count of matches) is not 1 then return "deferred"
            set p to item 1 of matches
            if not (frontmost of p) then return "background"
            if (count of windows of p) is 0 then return "deferred"
            set w to front window of p
            if not my selectedDebugger(w) then return "deferred"
            if (count of sheets of w) is not 0 then return "deferred"
            if my hasText(w, xpiName) and my hasText(w, expectedId) then return "installed"
            set loadButton to my exactButton(w, {"Load Temporary Add-on...", "Load Temporary Add-on…", "Load Temporary Add-on"})
            if loadButton is missing value then return "deferred"
            if not (frontmost of p) then return "deferred"
            perform action "AXPress" of loadButton
            repeat 20 times
                if not (frontmost of p) then return "deferred"
                if (count of sheets of w) is 1 then exit repeat
                delay 0.15
            end repeat
            if (count of sheets of w) is not 1 then return "deferred"
            set picker to sheet 1 of w
            if my exactButton(picker, {"Open"}) is missing value then return "deferred"
            if not (frontmost of p) then return "deferred"
            keystroke "g" using {command down, shift down}
            delay 0.4
            if not (frontmost of p) then return "deferred"
            -- Only write a path into the Go to Folder sheet's single editable
            -- field. If Firefox/macOS exposes a different layout, fail closed.
            if (count of sheets of picker) is not 1 then return "deferred"
            set goSheet to sheet 1 of picker
            set fields to {}
            repeat with e in entire contents of goSheet
                try
                    if (role of e is "AXTextField" or role of e is "AXComboBox") and (settable of attribute "AXValue" of e) then set end of fields to contents of e
                end try
            end repeat
            if (count of fields) is not 1 then return "deferred"
            set fieldRef to item 1 of fields
            set value of attribute "AXValue" of fieldRef to xpiPath
            if (value of attribute "AXValue" of fieldRef as text) is not xpiPath then return "deferred"
            if not (frontmost of p) then return "deferred"
            key code 36
            delay 0.4
            if not (frontmost of p) then return "deferred"
            if (count of sheets of w) is not 1 then return "deferred"
            set picker to sheet 1 of w
            -- Never confirm a different selected file.
            set selectedFile to false
            repeat with e in entire contents of picker
                try
                    if (value of attribute "AXSelected" of e) is true then
                        if (name of e as text) is xpiName then set selectedFile to true
                        if (value of e as text) is xpiName then set selectedFile to true
                    end if
                end try
            end repeat
            if not selectedFile then return "deferred"
            set openButton to my exactButton(picker, {"Open"})
            if openButton is missing value or not (frontmost of p) then return "deferred"
            perform action "AXPress" of openButton
            repeat 30 times
                if (count of sheets of w) is 0 then
                    if my hasText(w, xpiName) and my hasText(w, expectedId) then return "installed"
                end if
                delay 0.2
            end repeat
        end tell
    end timeout
    return "deferred"
end run
