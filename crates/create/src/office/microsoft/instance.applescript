on officeInstance()
    set instances to current application's NSRunningApplication's runningApplicationsWithBundleIdentifier:"__APP_ID__"
    if (instances's |count|() as integer) is 1 then return instances's objectAtIndex:0
    return missing value
end officeInstance

on instanceToken(instance)
    if instance is missing value then return ""
    if (instance's isTerminated() as boolean) then return ""
    set launched to instance's launchDate()
    if launched is missing value then return ""
    return ((instance's processIdentifier()) as text) & ":" & ((launched's timeIntervalSinceReferenceDate()) as text)
end instanceToken
