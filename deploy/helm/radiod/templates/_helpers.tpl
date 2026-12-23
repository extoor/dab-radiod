{{/* Names and shared fragments. */}}

{{- define "radiod.fullname" -}}
{{- if contains .Chart.Name .Release.Name -}}
{{- .Release.Name | trunc 63 | trimSuffix "-" -}}
{{- else -}}
{{- printf "%s-%s" .Release.Name .Chart.Name | trunc 63 | trimSuffix "-" -}}
{{- end -}}
{{- end -}}

{{- define "radiod.selector" -}}
app.kubernetes.io/name: {{ .Chart.Name }}
app.kubernetes.io/instance: {{ .Release.Name }}
{{- end -}}

{{- define "radiod.tag" -}}
{{- .Values.image.tag | default .Chart.AppVersion -}}
{{- end -}}

{{- define "radiod.labels" -}}
{{ include "radiod.selector" . }}
{{- /* Image Updater sets image.tag to <tag>@sha256:<digest>: a label takes only the tag. */}}
app.kubernetes.io/version: {{ regexReplaceAll "[^A-Za-z0-9_.-]" (splitList "@" (include "radiod.tag" .) | first) "_" | trunc 63 | trimAll "_.-" | quote }}
app.kubernetes.io/managed-by: {{ .Release.Service }}
helm.sh/chart: {{ printf "%s-%s" .Chart.Name .Chart.Version }}
{{- end -}}

{{/* rtl_tcp: (dict "host" … "port" … "cidr" … "name" …), checked. */}}
{{- define "radiod.rtl" -}}
{{- $rtl := required "rtl: rtl_tcp's host:port is required" .Values.rtl -}}
{{- if not (regexMatch "^[A-Za-z0-9.-]+:[0-9]{1,5}$" $rtl) -}}
{{- fail (printf "rtl: host:port (IPv4 or a name), not %q" $rtl) -}}
{{- end -}}
{{- $host := regexReplaceAll ":[0-9]+$" $rtl "" -}}
{{- $port := regexReplaceAll "^.*:" $rtl "" | int -}}
{{- $ip := regexMatch "^[0-9]{1,3}(\\.[0-9]{1,3}){3}$" $host -}}
{{- $cidr := .Values.rtlCidr | default (ternary (printf "%s/32" $host) "" $ip) -}}
{{- if and .Values.networkPolicy.enabled (not $cidr) -}}
{{- fail "rtlCidr: rtl_tcp's address range is required when rtl is a host name" -}}
{{- end -}}
{{- toJson (dict "host" $host "port" $port "cidr" $cidr "name" (not $ip)) -}}
{{- end -}}

{{/* avoidNodes: a block of host names (one per line) or a list. */}}
{{- define "radiod.avoidNodes" -}}
{{- $v := .Values.avoidNodes -}}
{{- $l := list -}}
{{- if kindIs "string" $v -}}
{{- range splitList "\n" $v }}{{ with trim . }}{{ $l = append $l . }}{{ end }}{{ end -}}
{{- else -}}
{{- $l = $v | default list -}}
{{- end -}}
{{- toJson $l -}}
{{- end -}}

{{/* affinity with the avoided nodes added to every node selector term. */}}
{{- define "radiod.affinity" -}}
{{- $aff := deepCopy (.Values.affinity | default dict) }}
{{- with fromJsonArray (include "radiod.avoidNodes" .) }}
{{- $na := get $aff "nodeAffinity" | default dict }}
{{- $req := get $na "requiredDuringSchedulingIgnoredDuringExecution" | default dict }}
{{- $expr := dict "key" "kubernetes.io/hostname" "operator" "NotIn" "values" . }}
{{- $out := list }}
{{- range get $req "nodeSelectorTerms" | default (list (dict)) }}
{{- $t := deepCopy . }}
{{- $_ := set $t "matchExpressions" (append (get $t "matchExpressions" | default list) $expr) }}
{{- $out = append $out $t }}
{{- end }}
{{- $_ := set $req "nodeSelectorTerms" $out }}
{{- $_ := set $na "requiredDuringSchedulingIgnoredDuringExecution" $req }}
{{- $_ := set $aff "nodeAffinity" $na }}
{{- end }}
{{- toJson $aff -}}
{{- end -}}
