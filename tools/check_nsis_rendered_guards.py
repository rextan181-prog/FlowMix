"""Assert guard placement in the actual rendered NSIS recipe, not just the template."""
import re,sys
from pathlib import Path

def require(c,msg):
    if not c: raise ValueError(msg)

def check(s):
    require('{{#each' not in s and '{{no-escape' not in s,'recipe not rendered')
    section=s.split('Section Install\n',1)[1].split('SectionEnd',1)[0]
    require('AllowSkipFiles off\n  SetOverwrite on' in section,'strict overwrite missing')
    require(re.search(r'ClearErrors\n  SetOutPath \$INSTDIR\n  !insertmacro FlowMixRequireSuccess',section),'unchecked actual path')
    require(re.search(r'GetTempFileName \$0 "\$INSTDIR"\n  !insertmacro FlowMixRequireSuccess .*?\n  ClearErrors\n  Delete "\$0"\n  !insertmacro FlowMixRequireSuccess',section),'actual probe missing')
    require(section.index('GetTempFileName') < section.index('CheckIfAppIsRunning'),'probe ordering')
    lines=section.splitlines(); ops=[i for i,l in enumerate(lines) if re.match(r'^\s*(File|CreateDirectory|WriteUninstaller) ',l)]
    require(len(ops)>=3,'payload or uninstaller missing')
    for i in ops:
        require(lines[i-1].strip()=='ClearErrors' and '!insertmacro FlowMixRequireSuccess' in lines[i+1],'unchecked payload operation')
    for f in ('${MAINBINARYNAME}.exe','flowmixctl.exe','uninstall.exe'):
        check='!insertmacro FlowMixRequireFile "$INSTDIR\\'+f+'"'
        require(check in section and section.index(check)<section.index('Create file associations'),'missing verified payload '+f)
    require(section.index('WriteUninstaller')<section.index('Create file associations'),'uninstaller after registration')
    require('IfErrors 0 +3\n  SetErrorLevel 2\n  Abort' in s,'failure handler missing')
    require('IfFileExists "${file}" +3 0\n  SetErrorLevel 2\n  Abort' in s,'file failure handler missing')

if __name__=='__main__':
    check(Path(sys.argv[1]).read_text(encoding='utf-8-sig'))
    print('Rendered NSIS guard structure: PASS (static only)')
