"""Static guard contract only, not a native installer test."""
from pathlib import Path
import unittest, re, sys
TEMPLATE = Path(sys.argv.pop(1)) if len(sys.argv)>1 and sys.argv[1].endswith('.nsi') else Path(__file__).resolve().parents[1]/'src-tauri/windows/installer.nsi'
SOURCE=TEMPLATE.read_text(encoding='utf-8-sig')
SECTION=SOURCE.split('Section Install\n',1)[1].split('SectionEnd',1)[0]

class InstallGuards(unittest.TestCase):
    def test_strict_no_skip_before_payload(self):
        self.assertRegex(SECTION, r'(?m)^  AllowSkipFiles off\n  SetOverwrite on\n')
        self.assertLess(SECTION.index('AllowSkipFiles off'), SECTION.index('File "${MAINBINARYSRCPATH}"'))
    def test_destination_preflight_before_app_shutdown(self):
        self.assertRegex(SECTION, r'(?s)ClearErrors\n  SetOutPath \$INSTDIR\n  !insertmacro FlowMixRequireSuccess .*?GetTempFileName \$0 "\$INSTDIR"\n  !insertmacro FlowMixRequireSuccess .*?Delete "\$0"\n  !insertmacro FlowMixRequireSuccess')
        self.assertLess(SECTION.index('GetTempFileName'),SECTION.index('CheckIfAppIsRunning'))
    def test_each_payload_copy_operation_checked_immediately(self):
        lines=SECTION.splitlines()
        selected=[i for i,line in enumerate(lines) if re.match(r'^\s*(File|CreateDirectory) ',line)]
        self.assertEqual(len(selected),4)
        for i in selected:
            self.assertEqual(lines[i-1].strip(),'ClearErrors')
            self.assertIn('!insertmacro FlowMixRequireSuccess',lines[i+1])
    def test_uninstaller_before_registration_and_checked(self):
        self.assertLess(SECTION.index('WriteUninstaller'),SECTION.index('Create file associations'))
        self.assertRegex(SECTION,r'(?m)^  ClearErrors\n  WriteUninstaller .*\n  !insertmacro FlowMixRequireSuccess')
    def test_failure_handlers_explicit_nonzero(self):
        for macro,jump in [('FlowMixRequireSuccess','IfErrors 0 +3'),('FlowMixRequireFile','IfFileExists "${file}" +3 0')]:
            m=re.search(r'!macro '+macro+r'\b.*?!macroend',SOURCE,re.S)
            self.assertIsNotNone(m)
            self.assertIn(jump,m[0]); self.assertIn('SetErrorLevel 2\n  Abort',m[0]);self.assertNotIn('MessageBox',m[0]);self.assertNotIn('Exec',m[0])
    def test_payload_presence_before_registration(self):
        for name in ('${MAINBINARYNAME}.exe','{{this}}','uninstall.exe'):
            check='!insertmacro FlowMixRequireFile "$INSTDIR\\'+name+'"'
            self.assertIn(check,SECTION)
            self.assertLess(SECTION.index(check),SECTION.index('Create file associations'))
    def test_core_registry_writes_checked(self):
        lines=SECTION.splitlines()
        for pattern in ('"${MANUPRODUCTKEY}" "" $INSTDIR','"MainBinaryName" "${MAINBINARYNAME}.exe"','"DisplayVersion" "${VERSION}"','"InstallLocation"','"UninstallString"'):
            i=next(i for i,line in enumerate(lines) if line.lstrip().startswith('WriteRegStr SHCTX') and pattern in line)
            self.assertEqual(lines[i-1].strip(),'ClearErrors')
            self.assertIn('!insertmacro FlowMixRequireSuccess',lines[i+1])
    def test_no_new_dangerous_runtime_actions_in_guard(self):
        pre=SECTION.split('CheckIfAppIsRunning',1)[0]
        for forbidden in ('icacls','takeown','ExecWait','ExecShell','RunAs','RMDir','Delete /','SetShellVarContext'):
            self.assertNotIn(forbidden,pre)
        self.assertEqual(pre.count('Delete '),1)
    def test_original_cli_receipt_regex_unchanged(self):
        self.assertEqual(len(re.findall(r'^\s*File\s+"\$\{MAINBINARYSRCPATH\}"\s*$',SOURCE,re.M)),1)
        self.assertEqual(len(re.findall(r'^\s*File\s+/a\s+"/oname=\{\{this\}\}"\s+"\{\{no-escape @key\}\}"\s*$',SOURCE,re.M)),1)

if __name__ == '__main__': unittest.main()
