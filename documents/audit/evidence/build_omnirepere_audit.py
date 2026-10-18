from pathlib import Path
from hashlib import sha256
from collections import Counter
import csv, json, re, xml.etree.ElementTree as ET, zipfile, os
root=Path('/mnt/data/omnirepere_audit_workspace')
base=root/'apps/ps-gui-native'
out=Path('/mnt/data')
code_ext={'.cpp','.h','.xaml','.idl'}
source_files=sorted(p for p in base.rglob('*') if p.is_file() and p.suffix in code_ext)
checks=[
 ('CATCH_ALL',re.compile(r'catch\s*\(\s*\.\.\.\s*\)')),
 ('RAW_THIS_ASYNC',re.compile(r'\[\s*this(?:\s*,|\s*\])')),
 ('ASYNC_IO',re.compile(r'\b(ReadFile|WriteFile|CancelIoEx|GetOverlappedResult|WaitForSingleObject)\s*\(')),
 ('UI_THREAD_BLOCK',re.compile(r'\b(join|sleep_for|Sleep|WaitForSingleObject)\s*\(')),
 ('QUEUE_ACCESS',re.compile(r'\.front\(\)|\.pop_front\(\)|pending\s*=\s*PendingAction')),
 ('PROCESS_LAUNCH',re.compile(r'\b(CreateProcessW|ShellExecuteExW|Shell_NotifyIconW|RegisterHotKey|UnregisterHotKey)\s*\(')),
 ('FILE_MUTATION',re.compile(r'(IFileOperation|PerformOperations|RenameItem\(|DeleteItems\(|CopyItems\(|MoveItems\()')),
 ('WIRE_LENGTH',re.compile(r'\b(reserve\(|resize\(|Varint\(\)|MaxPayload|sampleCount|sceneCount)')),
 ('UI_WINDOW',re.compile(r'FullSearchWindow|Activate\(|AppWindow\(')),
 ('BINARY_PACKAGING',re.compile(r'(WindowsPackageType|WindowsAppSDKSelfContained|PackageReference|VisualStudioVersion)')),
]
stats=[]; hits=Counter(); lines=0
with (out/'OmniRepere_GUI_Line_Static_Scan_2026-10-15.csv').open('w',newline='',encoding='utf-8-sig') as f:
 writer=csv.writer(f)
 writer.writerow(['relative_path','line_number','sha256_line_prefix16','static_tags','line_excerpt'])
 for p in source_files:
  s=p.read_text(encoding='utf-8-sig'); local=Counter(); lns=s.splitlines()
  for num,line in enumerate(lns,1):
   matched=[name for name,pat in checks if pat.search(line)]
   for m in matched: hits[m]+=1;local[m]+=1
   writer.writerow([str(p.relative_to(root)).replace('\\','/'),num,sha256(line.encode('utf-8')).hexdigest()[:16],';'.join(matched),line.strip()[:140]])
  lines+=len(lns)
  stats.append({'path':str(p.relative_to(root)),'lines':len(lns),'sha256':sha256(p.read_bytes()).hexdigest(), 'rule_matches':dict(local)})
xml_files=sorted([*base.glob('*.xaml'),base/'ps-gui-native.vcxproj',base/'Package.appxmanifest',base/'app.manifest'])
xml_results={}
for p in xml_files:
 try: ET.parse(p);xml_results[p.name]='PASS'
 except Exception as e:xml_results[p.name]=repr(e)
important={
 'P0_shell_perform_missing':'PerformOperations(' not in (base/'platform/ShellCapabilities.cpp').read_text('utf-8'),
 'P0_full_queue_front_unsafe': bool(re.search(r'!implementation->pendingCancels\.empty\(\);\s*\}\);\s*if\s*\(implementation->exitRequested\)\s*\{\s*return;\s*\}\s*action\s*=\s*std::move\(implementation->queue\.front\(\)\)',(base/'FullSearchWindow.cpp').read_text('utf-8'))),
 'P0_pipe_cancel_without_drain': (base/'ipc/SearchClient.cpp').read_text('utf-8').count('CancelIoEx(handle, &overlapped);')>=2,
 'P1_settings_single_pending_slot':(base/'SettingsWindow.cpp').read_text('utf-8').count('implementation->pending = PendingAction{};')>=8,
 'DOC_full_independent_window': 'winrt::make<FullSearchWindow>()' in (base/'MainWindow.cpp').read_text('utf-8'),
 'CONFIG_unpackaged': '<WindowsPackageType>None</WindowsPackageType>' in (base/'ps-gui-native.vcxproj').read_text('utf-8'),
}
archive=root/'documents/OmniRepere_GUI_v1.3.md'
metadata={'source_archive':'OmniRepere-GUI-audit-source-20261015.zip','source_archive_sha256':sha256((out/'OmniRepere-GUI-audit-source-20261015.zip').read_bytes()).hexdigest(),'source_code_interface_xaml_files':len(source_files),'source_code_interface_xaml_lines':lines,'all_zip_entry_count':len(zipfile.ZipFile(out/'OmniRepere-GUI-audit-source-20261015.zip').infolist()),'all_extracted_text_lines':sum(len(p.read_text('utf-8-sig').splitlines()) for p in root.rglob('*') if p.is_file() and p.suffix in code_ext|{'.md','.vcxproj','.appxmanifest','.manifest','.rc','.gitignore'}),'static_check_names':[x[0] for x in checks],'static_matches':dict(hits),'xml_parse':xml_results,'signature_assertions':important,'document_v13_sha256':sha256(archive.read_bytes()).hexdigest(),'files':stats,'execution_note':'Linux container only: no MSVC / Windows App SDK native compile, LogicProbe or ShellProbe runtime test.'}
(out/'OmniRepere_GUI_Audit_Coverage_2026-10-15.json').write_text(json.dumps(metadata,ensure_ascii=False,indent=2),encoding='utf-8')
print(json.dumps({k:v for k,v in metadata.items() if k!='files'},ensure_ascii=False,indent=2))
