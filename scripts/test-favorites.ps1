# Exercise only the two synthetic favorites in our isolated app configuration.
function Get-FlowFavoriteState {
    return (Get-Content -LiteralPath $settingsFile -Raw | ConvertFrom-Json -AsHashtable).preferences
}
Assert-FlowPreview $launcher 'flowGo' '配置工具' $true
Invoke-FlowButton $launcher '默认'
Assert-FlowPreview $launcher 'flowGo' '这个分类暂无可用收藏' $true
Invoke-FlowButton $launcher '工作'
Assert-FlowPreview $launcher 'flowGo' '配置工具' $true
Invoke-FlowButton $launcher '管理'
Assert-FlowPreview $settings 'flowGo 设置' '旧版工具' $true
Assert-FlowPreview $settings 'flowGo 设置' '修复' $true
Save-FlowWindow $settings 'favorites-manager'
Invoke-FlowButton $settings '编辑'
Save-FlowWindow $settings 'favorites-edit'
Set-FlowValue $settings '收藏显示名' '配置中心'
Invoke-FlowButton $settings '保存收藏'
if((Get-FlowFavoriteState).collection.labels.settings.name -ne '配置中心'){throw 'title not saved'}
Assert-FlowPreview $launcher 'flowGo' '配置中心' $true
Invoke-FlowButton $settings '修复'
Set-FlowValue $settings '筛选替换目标' '微信'
Invoke-FlowButton $settings '选择'
Assert-FlowPreview $settings 'flowGo 设置' '确认替换' $true
Save-FlowWindow $settings 'favorites-repair'
Invoke-FlowButton $settings '取消'
if((Get-FlowFavoriteState).favorites[1] -ne 'old-fixture'){throw 'changed before consent'}
Invoke-FlowButton $settings '修复'
Set-FlowValue $settings '筛选替换目标' '微信'
Invoke-FlowButton $settings '选择'
Invoke-FlowButton $settings '确认替换'
$state=Get-FlowFavoriteState
$id=$state.favorites[1]
if($id -notlike 'app:*' -or $state.collection.labels[$id].name -ne '旧版工具' -or $state.collection.labels[$id].category -ne '工作'){throw 'repair did not keep metadata'}
Assert-FlowPreview $settings 'flowGo 设置' '修复' $false
Assert-FlowPreview $launcher 'flowGo' '旧版工具' $true
Save-FlowWindow $launcher 'favorites-home'
Invoke-FlowButton $launcher '后移'
if((Get-FlowFavoriteState).favorites[0] -ne $id){throw 'unexpected favorite order'}
Invoke-FlowButton $settings '新增'
Set-FlowValue $settings '分类名称' '备用'
Invoke-FlowButton $settings '创建分类'
Invoke-FlowButton $settings '上移'
if((Get-FlowFavoriteState).collection.groups[0] -ne '备用'){throw 'group order'}
Invoke-FlowButton $settings '工作'
Invoke-FlowButton $settings '重命名'
Set-FlowValue $settings '分类名称' '研发'
Invoke-FlowButton $settings '保存分类'
if((Get-FlowFavoriteState).collection.labels[$id].category -ne '研发'){throw 'group rename'}
Invoke-FlowButton $settings '删除分类'
Invoke-FlowButton $settings '取消'
if((Get-FlowFavoriteState).collection.groups.Count -ne 2){throw 'group removed without confirmation'}
Invoke-FlowButton $settings '删除分类'
Invoke-FlowButton $settings '确认删除分类'
$state=Get-FlowFavoriteState
if($state.favorites.Count -ne 2 -or $state.collection.groups.Count -ne 1 -or $state.collection.labels[$id].category){throw 'delete must ungroup only'}
Invoke-FlowButton $settings '全部收藏'
Set-FlowValue $settings '筛选收藏' '旧版工具'
Assert-FlowPreview $settings 'flowGo 设置' '配置中心' $false
Invoke-FlowButton $settings '取消收藏'
$state=Get-FlowFavoriteState
if($state.favorites.Count -ne 1 -or $state.collection.labels.ContainsKey($id)){throw 'unfavorite failed'}
if(!(Test-Path -LiteralPath "$root/Desktop/微信.exe") -or (Test-Path -LiteralPath "$root/started.txt")){throw 'unexpected launch or file removal'}
Invoke-FlowLaunch @('--query','配置中心')
$launcher=Find-FlowWindow 'flowGo'
Assert-FlowPreview $launcher 'flowGo' '配置中心' $true
Invoke-FlowButton $settings '常规'
Invoke-FlowButton $settings 'English'
Invoke-FlowButton $settings 'Home Layout'
Invoke-FlowButton $settings 'Manage favorites'
Assert-FlowPreview $settings 'flowGo Settings' '备用' $true
Assert-FlowPreview $settings 'flowGo Settings' 'Default' $true
Assert-FlowPreview $settings 'flowGo Settings' '配置中心' $true
$before=Get-Content -LiteralPath $settingsFile -Raw
Invoke-FlowButton $settings 'Edit'
Set-FlowValue $settings 'Favorite name' 'Draft only'
Invoke-FlowButton $settings 'Cancel'
Invoke-FlowButton $settings 'Add'
Set-FlowValue $settings 'Category name' '备用'
Invoke-FlowButton $settings 'Create category'
Assert-FlowPreview $settings 'flowGo Settings' 'Category name already in use' $true
Invoke-FlowButton $settings 'Cancel'
if((Get-Content -LiteralPath $settingsFile -Raw) -cne $before){throw 'English draft or duplicate category changed favorites'}
Invoke-FlowButton $settings 'Back'
Invoke-FlowButton $settings 'General'
Invoke-FlowButton $settings '简体中文'
Invoke-FlowButton $settings '彻底退出 flowGo'
if(!$app.WaitForExit(3500) -or $app.ExitCode -ne 0){throw 'favorite shutdown failure'}
Write-Output 'named favorites, empty filter, edit, repair, reorder, group lifecycle, unpin and shutdown passed'
