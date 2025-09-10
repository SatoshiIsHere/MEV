import { SuiClient } from '@mysten/sui/client';

const SUI_TESTNET_RPC = 'https://fullnode.testnet.sui.io:443';

async function findAnyPools() {
  console.log('🔍 Simple Pool Search - Finding ANY pools on Sui Testnet');
  console.log('=======================================================');
  
  try {
    const suiClient = new SuiClient({ url: SUI_TESTNET_RPC });
    console.log('✅ Connected to Sui Testnet:', SUI_TESTNET_RPC);
    
    // 1. 최근 트랜잭션들을 모두 조회해서 풀 관련 활동 찾기
    console.log('\n🔍 Searching recent transactions for any pool activity...');
    
    const recentTxs = await suiClient.queryTransactionBlocks({
      limit: 50,
      options: { 
        showEffects: true, 
        showObjectChanges: true,
        showInput: true
      }
    });
    
    console.log(`Found ${recentTxs.data.length} recent transactions`);
    
    const poolObjects = [];
    
    for (let i = 0; i < recentTxs.data.length; i++) {
      const tx = recentTxs.data[i];
      console.log(`\n📋 Transaction ${i + 1}: ${tx.digest}`);
      
      // 오브젝트 변경사항에서 풀 관련 것들 찾기
      if (tx.objectChanges) {
        for (const change of tx.objectChanges) {
          if (change.type === 'created' || change.type === 'mutated') {
            const objectType = change.objectType || '';
            const objectId = change.objectId;
            
            // 풀, DEX, 스왑 관련 키워드 검색
            const poolKeywords = ['pool', 'Pool', 'swap', 'Swap', 'dex', 'DEX', 'liquidity', 'Liquidity'];
            const isPoolRelated = poolKeywords.some(keyword => objectType.includes(keyword));
            
            if (isPoolRelated) {
              console.log(`   🏊 Pool-related object found:`);
              console.log(`      ID: ${objectId}`);
              console.log(`      Type: ${objectType}`);
              console.log(`      Change: ${change.type}`);
              
              poolObjects.push({
                id: objectId,
                type: objectType,
                changeType: change.type,
                transaction: tx.digest
              });
            }
          }
        }
      }
      
      // 입력 오브젝트들 확인 (타입 안전하게)
      try {
        const txData = tx.transaction?.data?.transaction;
        if (txData && 'inputs' in txData && Array.isArray(txData.inputs)) {
          for (const input of txData.inputs) {
            if (typeof input === 'object' && input && 'objectId' in input) {
              console.log(`   📥 Input object: ${input.objectId}`);
            }
          }
        }
      } catch (error) {
        // 입력 분석 실패해도 계속 진행
      }
    }
    
    // 2. 발견된 풀 오브젝트들 검증
    console.log('\n🎯 Pool Objects Summary:');
    console.log('========================');
    
    if (poolObjects.length > 0) {
      console.log(`Found ${poolObjects.length} potential pool objects:`);
      
      for (let i = 0; i < poolObjects.length; i++) {
        const pool = poolObjects[i];
        console.log(`\n✅ Pool ${i + 1}:`);
        console.log(`   ID: ${pool.id}`);
        console.log(`   Type: ${pool.type}`);
        console.log(`   Transaction: ${pool.transaction}`);
        
        // 이 오브젝트가 실제로 접근 가능한지 확인
        try {
          const poolData = await suiClient.getObject({
            id: pool.id,
            options: { showContent: true, showType: true, showOwner: true }
          });
          
          if (poolData.data) {
            console.log(`   ✅ Object accessible!`);
            console.log(`   Owner: ${JSON.stringify(poolData.data.owner)}`);
            console.log(`   🦀 For Rust MEV Bot:`);
            console.log(`   let pool_id = "${pool.id}".parse::<ObjectID>()?;`);
          } else {
            console.log(`   ❌ Object not accessible`);
          }
        } catch (error) {
          console.log(`   ❌ Error accessing object: ${(error as Error).message}`);
        }
      }
    } else {
      console.log('❌ No pool-related objects found in recent transactions');
      
      // 3. 대안: 알려진 DEX 패키지들 확인
      console.log('\n💡 Checking known DEX packages on Sui Testnet...');
      
      const knownDexPackages = [
        '0x0c7ae833c220aa73a3643a0d508afa4ac5d50d97312ea4584e35f9eb21b9df12', // Cetus CLMM
        '0x2918cf39850de6d5d94d8196dc878c8c722cd79db659318e00bff57fbb4e2ede', // Cetus Integrate
        '0x91bfbc386a41afcfd9b2533058d7e915a1d3829089cc268ff4333d54d6339ca1', // Turbos (example)
      ];
      
      for (const packageId of knownDexPackages) {
        try {
          const packageData = await suiClient.getObject({
            id: packageId,
            options: { showContent: true }
          });
          
          if (packageData.data) {
            console.log(`✅ Package ${packageId} exists and is accessible`);
            console.log(`   🦀 Can be used as fallback pool object for testing:`);
            console.log(`   let pool_id = "${packageId}".parse::<ObjectID>()?;`);
          }
        } catch (error) {
          console.log(`❌ Package ${packageId} not accessible: ${(error as Error).message}`);
        }
      }
    }
    
  } catch (error) {
    console.error('❌ Error in simple pool search:', error);
  }
}

// 실행
findAnyPools().catch(console.error);
