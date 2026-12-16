-- Excel can omit sheets or reuse a paper size when
-- exporting a whole workbook. Export sheets in place to retain cross-sheet formulas.
set visibleSheets to {}
repeat with currentSheet in (get worksheets of ownedDoc)
    if (get visible of currentSheet) is sheet visible then set end of visibleSheets to contents of currentSheet
end repeat
if (count of visibleSheets) < 2 or (get protect structure of ownedDoc) or (count of chart sheets of ownedDoc) > 0 then
    save workbook as ownedDoc filename outputPath file format PDF file format add to most recently used list false
else
    set sheetIndex to 0
    repeat with currentSheet in visibleSheets
        set conversionStage to "exporting Excel sheet " & (get name of currentSheet)
        set visible of currentSheet to sheet visible
        activate object currentSheet
        repeat with otherSheet in visibleSheets
            if (get name of otherSheet) is not (get name of currentSheet) then set visible of otherSheet to sheet hidden
        end repeat
        set sheetIndex to sheetIndex + 1
        save workbook as ownedDoc filename (outputPath & "." & sheetIndex & ".pdf") file format PDF file format add to most recently used list false
    end repeat
    my writeState(outputPath & ".sheets", sheetIndex as text)
end if
