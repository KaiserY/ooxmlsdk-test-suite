
/mnt/c/Program Files/Microsoft Office/root/vfs/ProgramFilesCommonX64/Microsoft Shared/Office16/MSO.DLL:     file format pei-x86-64


Disassembly of section .text:

0000000180b90d80 <.text+0xb8fd80>:
   180b90d80:	48 89 5c 24 08       	mov    QWORD PTR [rsp+0x8],rbx
   180b90d85:	57                   	push   rdi
   180b90d86:	48 83 ec 20          	sub    rsp,0x20
   180b90d8a:	41 b8 50 00 00 00    	mov    r8d,0x50
   180b90d90:	48 8b fa             	mov    rdi,rdx
   180b90d93:	48 8b d9             	mov    rbx,rcx
   180b90d96:	e8 b8 87 58 ff       	call   0x180119553
   180b90d9b:	85 c0                	test   eax,eax
   180b90d9d:	75 60                	jne    0x180b90dff
   180b90d9f:	39 03                	cmp    DWORD PTR [rbx],eax
   180b90da1:	75 59                	jne    0x180b90dfc
   180b90da3:	48 8b 4b 50          	mov    rcx,QWORD PTR [rbx+0x50]
   180b90da7:	48 8b 47 50          	mov    rax,QWORD PTR [rdi+0x50]
   180b90dab:	48 85 c9             	test   rcx,rcx
   180b90dae:	74 21                	je     0x180b90dd1
   180b90db0:	48 85 c0             	test   rax,rax
   180b90db3:	75 07                	jne    0x180b90dbc
   180b90db5:	b8 01 00 00 00       	mov    eax,0x1
   180b90dba:	eb 43                	jmp    0x180b90dff
   180b90dbc:	41 b8 04 00 00 00    	mov    r8d,0x4
   180b90dc2:	48 8b d0             	mov    rdx,rax
   180b90dc5:	ff 15 05 6d e7 00    	call   QWORD PTR [rip+0xe76d05]        # 0x181a07ad0
   180b90dcb:	85 c0                	test   eax,eax
   180b90dcd:	75 30                	jne    0x180b90dff
   180b90dcf:	eb 05                	jmp    0x180b90dd6
   180b90dd1:	48 85 c0             	test   rax,rax
   180b90dd4:	75 26                	jne    0x180b90dfc
   180b90dd6:	8b 4b 60             	mov    ecx,DWORD PTR [rbx+0x60]
   180b90dd9:	3b 4f 60             	cmp    ecx,DWORD PTR [rdi+0x60]
   180b90ddc:	73 0b                	jae    0x180b90de9
   180b90dde:	8b 47 64             	mov    eax,DWORD PTR [rdi+0x64]
   180b90de1:	39 43 64             	cmp    DWORD PTR [rbx+0x64],eax
   180b90de4:	77 16                	ja     0x180b90dfc
   180b90de6:	3b 4f 60             	cmp    ecx,DWORD PTR [rdi+0x60]
   180b90de9:	76 0d                	jbe    0x180b90df8
   180b90deb:	8b 4f 64             	mov    ecx,DWORD PTR [rdi+0x64]
   180b90dee:	33 c0                	xor    eax,eax
   180b90df0:	39 4b 64             	cmp    DWORD PTR [rbx+0x64],ecx
   180b90df3:	0f 92 c0             	setb   al
   180b90df6:	eb 07                	jmp    0x180b90dff
   180b90df8:	33 c0                	xor    eax,eax
   180b90dfa:	eb 03                	jmp    0x180b90dff
   180b90dfc:	83 c8 ff             	or     eax,0xffffffff
   180b90dff:	48 8b 5c 24 30       	mov    rbx,QWORD PTR [rsp+0x30]
   180b90e04:	48 83 c4 20          	add    rsp,0x20
   180b90e08:	5f                   	pop    rdi
   180b90e09:	c3                   	ret
