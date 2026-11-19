
/mnt/c/Program Files/Microsoft Office/root/vfs/ProgramFilesCommonX64/Microsoft Shared/Office16/MSO.DLL:     file format pei-x86-64


Disassembly of section .text:

0000000180683708 <.text+0x682708>:
   180683708:	40 53                	rex push rbx
   18068370a:	55                   	push   rbp
   18068370b:	56                   	push   rsi
   18068370c:	57                   	push   rdi
   18068370d:	48 83 ec 28          	sub    rsp,0x28
   180683711:	48 8b f2             	mov    rsi,rdx
   180683714:	48 89 91 d8 00 00 00 	mov    QWORD PTR [rcx+0xd8],rdx
   18068371b:	48 8b c1             	mov    rax,rcx
   18068371e:	48 8d 69 18          	lea    rbp,[rcx+0x18]
   180683722:	33 ff                	xor    edi,edi
   180683724:	4c 8d 0d 55 d6 50 00 	lea    r9,[rip+0x50d655]        # 0x180b90d80
   18068372b:	48 f7 d8             	neg    rax
   18068372e:	89 7c 24 50          	mov    DWORD PTR [rsp+0x50],edi
   180683732:	48 8b d9             	mov    rbx,rcx
   180683735:	4c 8d 44 24 50       	lea    r8,[rsp+0x50]
   18068373a:	48 1b d2             	sbb    rdx,rdx
   18068373d:	48 8b ce             	mov    rcx,rsi
   180683740:	48 23 d5             	and    rdx,rbp
   180683743:	ff 15 af 6a 38 01    	call   QWORD PTR [rip+0x1386aaf]        # 0x181a0a1f8
   180683749:	85 c0                	test   eax,eax
   18068374b:	75 0e                	jne    0x18068375b
   18068374d:	89 7b 08             	mov    DWORD PTR [rbx+0x8],edi
   180683750:	8b c7                	mov    eax,edi
   180683752:	48 83 c4 28          	add    rsp,0x28
   180683756:	5f                   	pop    rdi
   180683757:	5e                   	pop    rsi
   180683758:	5d                   	pop    rbp
   180683759:	5b                   	pop    rbx
   18068375a:	c3                   	ret
   18068375b:	8b 54 24 50          	mov    edx,DWORD PTR [rsp+0x50]
   18068375f:	48 8b ce             	mov    rcx,rsi
   180683762:	e8 75 0e 3d 00       	call   0x180a545dc
   180683767:	8b 48 60             	mov    ecx,DWORD PTR [rax+0x60]
   18068376a:	39 4b 78             	cmp    DWORD PTR [rbx+0x78],ecx
   18068376d:	77 20                	ja     0x18068378f
   18068376f:	8b 48 64             	mov    ecx,DWORD PTR [rax+0x64]
   180683772:	39 4b 7c             	cmp    DWORD PTR [rbx+0x7c],ecx
   180683775:	77 18                	ja     0x18068378f
   180683777:	48 8b d5             	mov    rdx,rbp
   18068377a:	48 8b c8             	mov    rcx,rax
   18068377d:	e8 e2 63 05 00       	call   0x1806d9b64
   180683782:	8b f8                	mov    edi,eax
   180683784:	85 c0                	test   eax,eax
   180683786:	78 c8                	js     0x180683750
   180683788:	b9 02 00 00 00       	mov    ecx,0x2
   18068378d:	eb 05                	jmp    0x180683794
   18068378f:	b9 01 00 00 00       	mov    ecx,0x1
   180683794:	89 4b 08             	mov    DWORD PTR [rbx+0x8],ecx
   180683797:	eb b7                	jmp    0x180683750
   180683799:	cc                   	int3
