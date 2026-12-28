use framework "AppKit"
use scripting additions

__INSTANCE_HELPERS__

on run argv
    set expected to item 1 of argv
    if expected is "" then return
    set instance to my officeInstance()
    if (my instanceToken(instance)) is not expected then return
    if application id "__APP_ID__" is not running then return

    with timeout of 3 seconds
        tell application id "__APP_ID__" to set documentCount to count of __DOCUMENTS__
    end timeout
    if documentCount is 0 and (my instanceToken(my officeInstance())) is expected then
        -- Request a normal quit of the exact process. Never force-quit or discard documents.
        instance's terminate()
    end if
end run
