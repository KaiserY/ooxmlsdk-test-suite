
/mnt/c/Program Files/Microsoft Office/root/vfs/ProgramFilesCommonX64/Microsoft Shared/Office16/MSO.DLL:     file format pei-x86-64


Disassembly of section .text:

00000001806de67c <.text+0x6dd67c>:
   1806de67c:	40 53                	rex push rbx
   1806de67e:	55                   	push   rbp
   1806de67f:	56                   	push   rsi
   1806de680:	57                   	push   rdi
   1806de681:	48 83 ec 28          	sub    rsp,0x28
   1806de685:	48 8b d9             	mov    rbx,rcx
   1806de688:	33 ed                	xor    ebp,ebp
   1806de68a:	48 89 69 30          	mov    QWORD PTR [rcx+0x30],rbp
   1806de68e:	48 89 69 28          	mov    QWORD PTR [rcx+0x28],rbp
   1806de692:	48 89 69 50          	mov    QWORD PTR [rcx+0x50],rbp
   1806de696:	83 c8 ff             	or     eax,0xffffffff
   1806de699:	89 41 5c             	mov    DWORD PTR [rcx+0x5c],eax
   1806de69c:	89 41 58             	mov    DWORD PTR [rcx+0x58],eax
   1806de69f:	89 69 68             	mov    DWORD PTR [rcx+0x68],ebp
   1806de6a2:	48 8d 79 70          	lea    rdi,[rcx+0x70]
   1806de6a6:	8d 75 02             	lea    esi,[rbp+0x2]
   1806de6a9:	48 8b cf             	mov    rcx,rdi
   1806de6ac:	e8 eb 00 00 00       	call   0x1806de79c
   1806de6b1:	48 83 c7 20          	add    rdi,0x20
   1806de6b5:	48 83 ee 01          	sub    rsi,0x1
   1806de6b9:	75 ee                	jne    0x1806de6a9
   1806de6bb:	48 8d 05 f6 f2 41 01 	lea    rax,[rip+0x141f2f6]        # 0x181afd9b8
   1806de6c2:	48 89 83 f0 00 00 00 	mov    QWORD PTR [rbx+0xf0],rax
   1806de6c9:	89 ab fc 00 00 00    	mov    DWORD PTR [rbx+0xfc],ebp
   1806de6cf:	48 89 ab 08 01 00 00 	mov    QWORD PTR [rbx+0x108],rbp
   1806de6d6:	48 89 83 18 01 00 00 	mov    QWORD PTR [rbx+0x118],rax
   1806de6dd:	89 ab 24 01 00 00    	mov    DWORD PTR [rbx+0x124],ebp
   1806de6e3:	48 89 ab 30 01 00 00 	mov    QWORD PTR [rbx+0x130],rbp
   1806de6ea:	48 89 ab b0 00 00 00 	mov    QWORD PTR [rbx+0xb0],rbp
   1806de6f1:	48 89 ab c0 00 00 00 	mov    QWORD PTR [rbx+0xc0],rbp
   1806de6f8:	89 ab c8 00 00 00    	mov    DWORD PTR [rbx+0xc8],ebp
   1806de6fe:	66 c7 83 cc 00 00 00 	mov    WORD PTR [rbx+0xcc],0x1
   1806de705:	01 00 
   1806de707:	83 c8 ff             	or     eax,0xffffffff
   1806de70a:	89 43 38             	mov    DWORD PTR [rbx+0x38],eax
   1806de70d:	89 43 3c             	mov    DWORD PTR [rbx+0x3c],eax
   1806de710:	89 43 40             	mov    DWORD PTR [rbx+0x40],eax
   1806de713:	89 43 44             	mov    DWORD PTR [rbx+0x44],eax
   1806de716:	89 ab 48 01 00 00    	mov    DWORD PTR [rbx+0x148],ebp
   1806de71c:	48 89 ab 40 01 00 00 	mov    QWORD PTR [rbx+0x140],rbp
   1806de723:	c7 43 48 01 00 00 00 	mov    DWORD PTR [rbx+0x48],0x1
   1806de72a:	48 89 ab d8 00 00 00 	mov    QWORD PTR [rbx+0xd8],rbp
   1806de731:	48 89 ab e0 00 00 00 	mov    QWORD PTR [rbx+0xe0],rbp
   1806de738:	48 89 ab e8 00 00 00 	mov    QWORD PTR [rbx+0xe8],rbp
   1806de73f:	89 ab d0 00 00 00    	mov    DWORD PTR [rbx+0xd0],ebp
   1806de745:	c7 83 4c 01 00 00 00 	mov    DWORD PTR [rbx+0x14c],0x1000000
   1806de74c:	00 00 01 
   1806de74f:	48 89 2b             	mov    QWORD PTR [rbx],rbp
   1806de752:	48 89 ab 50 01 00 00 	mov    QWORD PTR [rbx+0x150],rbp
   1806de759:	48 89 ab 58 01 00 00 	mov    QWORD PTR [rbx+0x158],rbp
   1806de760:	48 89 ab 60 01 00 00 	mov    QWORD PTR [rbx+0x160],rbp
   1806de767:	66 c7 83 70 01 00 00 	mov    WORD PTR [rbx+0x170],0x1
   1806de76e:	01 00 
   1806de770:	89 ab 74 01 00 00    	mov    DWORD PTR [rbx+0x174],ebp
   1806de776:	40 88 6b 4c          	mov    BYTE PTR [rbx+0x4c],bpl
   1806de77a:	40 88 ab 72 01 00 00 	mov    BYTE PTR [rbx+0x172],bpl
   1806de781:	48 89 ab 68 01 00 00 	mov    QWORD PTR [rbx+0x168],rbp
   1806de788:	48 89 ab b8 00 00 00 	mov    QWORD PTR [rbx+0xb8],rbp
   1806de78f:	48 8b c3             	mov    rax,rbx
   1806de792:	48 83 c4 28          	add    rsp,0x28
   1806de796:	5f                   	pop    rdi
   1806de797:	5e                   	pop    rsi
   1806de798:	5d                   	pop    rbp
   1806de799:	5b                   	pop    rbx
   1806de79a:	c3                   	ret
