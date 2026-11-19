using System;using System.IO;using System.Collections.Generic;
public static class BibliographySnapshot {
 public static Dictionary<string,object> Capture(object document,string path) {
  File.WriteAllText(path+".phase.txt","read-only field snapshot started");
  dynamic d=document;var fields=new List<object>();int count=(int)d.Fields.Count;
  File.AppendAllText(path+".phase.txt","\nfield count observed="+count);
  for(int i=1;i<=count;i++){dynamic f=d.Fields.Item(i);fields.Add(new Dictionary<string,object>{{"code",(string)f.Code.Text},{"cached_result",(string)f.Result.Text},{"locked",(bool)f.Locked},{"type",(int)f.Type}});}
  File.WriteAllText(path,(string)d.WordOpenXML);
  File.AppendAllText(path+".phase.txt","\nread-only field snapshot completed");
  return new Dictionary<string,object>{{"fields",fields},{"explicit_update_performed",false},{"word_open_xml_observed",true},{"qualification","Read-only post-export cache; PDF is authoritative. No explicit Update; live Document reacquired after print-time field replacement."}};
 }
}